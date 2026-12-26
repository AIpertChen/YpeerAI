//! Scoring engine (G4 will add entry x exit combination on top of this).

/// Median of a sample set; `None` when empty. Input need not be sorted.
pub fn median(samples: &[f64]) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut v: Vec<f64> = samples.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = v.len() / 2;
    if v.len() % 2 == 1 {
        Some(v[mid])
    } else {
        Some((v[mid - 1] + v[mid]) / 2.0)
    }
}

/// 95th percentile (nearest-rank); `None` when empty.
pub fn p95(samples: &[f64]) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut v: Vec<f64> = samples.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((0.95 * v.len() as f64).ceil() as usize).saturating_sub(1);
    Some(v[idx.min(v.len() - 1)])
}

/// Acceptance gates (v0.6.3, user decision 2026-12-26): BOTH must
/// hold — RTT median <= 130ms AND p95 < 300ms. p95 was record-only
/// before v0.6.3; it is now a hard gate.
pub const ACCEPT_MEDIAN_MAX_MS: f64 = 130.0;
pub const ACCEPT_P95_MAX_MS: f64 = 300.0;

/// True only when both acceptance gates pass. Missing p95 cannot pass:
/// no tail data, no acceptance claim.
pub fn acceptance_pass(median_ms: f64, p95_ms: Option<f64>) -> bool {
    median_ms <= ACCEPT_MEDIAN_MAX_MS && p95_ms.is_some_and(|p| p < ACCEPT_P95_MAX_MS)
}

/// Jitter: population standard deviation of samples (ms).
/// Recorded for stability; acceptance uses median + p95 gates.
pub fn jitter(samples: &[f64]) -> Option<f64> {
    if samples.len() < 2 {
        return samples.first().map(|_| 0.0);
    }
    let mean = samples.iter().sum::<f64>() / samples.len() as f64;
    let var = samples.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / samples.len() as f64;
    Some(var.sqrt())
}

/// Decimate a series to at most `max_points` for chart drawing, keeping
/// first/last points. Rendering cost stays flat regardless of history size.
pub fn decimate<T: Clone>(points: &[T], max_points: usize) -> Vec<T> {
    if max_points == 0 || points.len() <= max_points {
        return points.to_vec();
    }
    let step = points.len() as f64 / max_points as f64;
    let mut out: Vec<T> = (0..max_points)
        .map(|i| points[(i as f64 * step) as usize].clone())
        .collect();
    if let Some(last) = points.last() {
        out.push(last.clone());
    }
    out
}

/// Entry score 0..=100 (v0.6.1 model). Median latency is only part of
/// the story: p95/jitter are heavily penalized (a 57ms median with
/// 1067ms p95 must not rank first), and entries that failed TLS/trace
/// verification are strongly demoted while verified entries (TLS ok +
/// colo known) get a bonus, so usable lines always outrank unverified
/// ones with a lucky median.
#[allow(clippy::too_many_arguments)]
pub fn entry_score(
    tcp_median_ms: f64,
    tcp_p95_ms: Option<f64>,
    jitter_ms: Option<f64>,
    tls_ms: Option<f64>,
    download_mbps: Option<f64>,
    verified: bool,
    fine_done: bool,
    ws_ok: Option<bool>,
) -> f64 {
    let latency_part = 100.0 * (-tcp_median_ms / 180.0).exp();
    let p95_part = tcp_p95_ms
        .map(|p| 100.0 * (-p / 300.0).exp())
        .unwrap_or(30.0);
    let tls_part = tls_ms.map(|t| 100.0 * (-t / 250.0).exp()).unwrap_or(0.0);
    let speed_part = download_mbps
        .map(|s| (s / 50.0 * 100.0).min(100.0))
        .unwrap_or(0.0);
    let mut score = 0.35 * latency_part + 0.25 * p95_part + 0.15 * tls_part + 0.10 * speed_part;
    // Jitter penalty: stddev above ~30ms starts hurting, capped at -20.
    if let Some(j) = jitter_ms {
        score -= ((j - 30.0).max(0.0) / 15.0).min(20.0);
    }
    // Dual acceptance gates (v0.6.3): pass earns a bonus, fail is
    // demoted even with a lucky median (49ms median / 1067ms p95).
    if acceptance_pass(tcp_median_ms, tcp_p95_ms) {
        score += 8.0;
    } else {
        score -= 12.0;
    }
    // WebSocket handshake (v0.6.4): proven WS is the strongest
    // usability signal; known-broken WS demotes even a verified
    // entry, because the node traffic itself would be closed.
    match ws_ok {
        Some(true) => score += 8.0,
        Some(false) => score -= 12.0,
        None => {}
    }
    if verified {
        score += 15.0;
    } else if fine_done {
        // Fine probe ran and verification failed: likely unusable.
        score -= 18.0;
    } else {
        // Coarse-only, not yet verified.
        score -= 6.0;
    }
    score.clamp(0.0, 100.0)
}

/// Country preference bonus for exit scoring. SG/JP/KR are preferred;
/// HK is penalized and flagged as not recommended for AI login-class
/// targets; CN is heavily penalized — an egress inside CN defeats the
/// purpose of the route, however fast it looks locally (v0.6.8).
pub fn country_bonus(country: Option<&str>) -> f64 {
    match country {
        Some("SG") | Some("JP") | Some("KR") => 8.0,
        Some("HK") => -12.0,
        Some("CN") => -40.0,
        Some(_) => 0.0,
        None => -4.0,
    }
}

/// Exit suitability score 0..=100 (v0.6.8 model).
///
/// The real route is user -> CF entry -> Worker -> ProxyIP -> target.
/// Local probes measure user -> ProxyIP, which mixes in the user's own
/// broadband path and says nothing about the Worker -> ProxyIP leg
/// (field case: local exit leg 1003ms, combined estimate 1053ms, yet
/// the imported node ran end-to-end at 216ms). Local latency magnitudes
/// therefore NEVER enter this score: only reachability (probe answered
/// at all), target-site success rate, egress country and country
/// preference count. The latency arguments are kept so callers pass the
/// same data; only their presence is used.
pub fn exit_score(
    tcp_median_ms: Option<f64>,
    target_median_ms: Option<f64>,
    success_rate: f64,
    country: Option<&str>,
) -> f64 {
    let reachable = tcp_median_ms.is_some() || target_median_ms.is_some();
    let base = success_rate.clamp(0.0, 1.0) * 65.0 + if reachable { 20.0 } else { 0.0 };
    (base + country_bonus(country)).clamp(0.0, 100.0)
}

/// Coarse region of a Cloudflare colo code, for distance-tier
/// estimation only. Unknown colos return None (no estimate given).
fn colo_region(colo: &str) -> Option<&'static str> {
    Some(match colo {
        "HKG" | "TPE" | "KHH" | "NRT" | "KIX" | "NGO" | "FUK" | "ICN" | "PVG" | "PEK" | "CAN"
        | "SZX" => "EA",
        "SIN" | "KUL" | "BKK" | "SGN" | "HAN" | "MNL" | "CGK" | "DPS" => "SEA",
        "SYD" | "MEL" | "BNE" | "PER" | "AKL" => "OC",
        "BOM" | "DEL" | "MAA" | "BLR" | "HYD" | "CCU" => "SA",
        "DXB" | "DOH" | "RUH" | "KWI" | "MCT" | "BAH" => "ME",
        "FRA" | "MUC" | "BER" | "AMS" | "CDG" | "LHR" | "MAD" | "BCN" | "MXP" | "FCO" | "ZRH"
        | "VIE" | "PRG" | "WAW" | "ARN" | "CPH" | "OSL" | "HEL" | "DUB" | "BRU" | "LIS" | "ATH"
        | "OTP" | "BUD" | "SOF" | "ZAG" => "EU",
        "LAX" | "SJC" | "SFO" | "SEA" | "PDX" | "DEN" | "PHX" | "LAS" | "SLC" | "DFW" | "IAH"
        | "AUS" | "ORD" | "MSP" | "DTW" | "ATL" | "MIA" | "IAD" | "EWR" | "JFK" | "BOS" | "YYZ"
        | "YVR" | "YUL" | "MEX" | "QRO" => "NA",
        "GRU" | "GIG" | "SCL" | "BOG" | "LIM" | "EZE" => "SAM",
        "JNB" | "CPT" | "LOS" | "NBO" | "CAI" | "CMN" => "AF",
        _ => return None,
    })
}

/// Country a colo sits in (subset, for the same-country tier).
fn colo_country(colo: &str) -> Option<&'static str> {
    Some(match colo {
        "HKG" => "HK",
        "TPE" | "KHH" => "TW",
        "NRT" | "KIX" | "NGO" | "FUK" => "JP",
        "ICN" => "KR",
        "SIN" => "SG",
        "KUL" => "MY",
        "BKK" => "TH",
        "SGN" | "HAN" => "VN",
        "MNL" => "PH",
        "CGK" | "DPS" => "ID",
        "SYD" | "MEL" | "BNE" | "PER" => "AU",
        "AKL" => "NZ",
        "FRA" | "MUC" | "BER" => "DE",
        "AMS" => "NL",
        "CDG" => "FR",
        "LHR" => "GB",
        "PVG" | "PEK" | "CAN" | "SZX" => "CN",
        "YYZ" | "YVR" | "YUL" => "CA",
        "MEX" | "QRO" => "MX",
        _ => return None,
    })
}

fn country_region(country: &str) -> Option<&'static str> {
    Some(match country {
        "HK" | "TW" | "JP" | "KR" | "CN" | "MN" => "EA",
        "SG" | "MY" | "TH" | "VN" | "PH" | "ID" | "KH" | "LA" | "MM" | "BN" => "SEA",
        "AU" | "NZ" => "OC",
        "IN" | "PK" | "BD" | "LK" | "NP" => "SA",
        "AE" | "QA" | "SA" | "KW" | "OM" | "BH" | "IL" | "TR" => "ME",
        "DE" | "NL" | "FR" | "GB" | "ES" | "IT" | "CH" | "AT" | "CZ" | "PL" | "SE" | "DK"
        | "NO" | "FI" | "IE" | "BE" | "PT" | "GR" | "RO" | "HU" | "BG" | "HR" | "UA" => "EU",
        "US" | "CA" | "MX" => "NA",
        "BR" | "CL" | "CO" | "PE" | "AR" => "SAM",
        "ZA" | "NG" | "KE" | "EG" | "MA" => "AF",
        _ => return None,
    })
}

/// Rough Worker -> ProxyIP leg estimate from geography alone:
/// entry colo region to exit country region, in coarse tiers.
/// This is a distance estimate, NOT a measurement — the UI labels it
/// as such. None when either side's region is unknown (no fake number).
pub fn region_distance_estimate_ms(colo: Option<&str>, exit_country: Option<&str>) -> Option<f64> {
    let colo = colo.filter(|c| !c.is_empty() && *c != "UNK")?;
    let country = exit_country?;
    if colo_country(colo) == Some(country) {
        return Some(10.0);
    }
    let a = colo_region(colo)?;
    let b = country_region(country)?;
    if a == b {
        return Some(match a {
            "NA" => 50.0,
            "SAM" | "AF" => 60.0,
            _ => 35.0,
        });
    }
    let pair = if a < b { (a, b) } else { (b, a) };
    Some(match pair {
        ("EA", "SEA") => 60.0,
        ("OC", "SEA") => 80.0,
        ("EA", "OC") => 110.0,
        ("EA", "SA") | ("SA", "SEA") => 80.0,
        ("EU", "ME") => 70.0,
        ("EU", "NA") => 90.0,
        ("EA", "EU") => 170.0,
        ("EU", "SEA") => 150.0,
        ("EA", "NA") => 140.0,
        ("NA", "SEA") => 180.0,
        ("NA", "SAM") => 110.0,
        ("AF", "EU") => 90.0,
        _ => 140.0,
    })
}

/// Entry candidate for combination (decoupled from probe types).
#[derive(Debug, Clone)]
pub struct EntryCand {
    pub ip: String,
    pub port: u16,
    pub colo: Option<String>,
    /// Why colo is unknown (short label), shown instead of bare unknown.
    pub colo_note: Option<String>,
    pub median_ms: f64,
    pub p95_ms: Option<f64>,
    pub score: f64,
}

/// Exit candidate for combination.
#[derive(Debug, Clone)]
pub struct ExitCand {
    pub host: String,
    #[allow(dead_code)] // kept for proxyip export/config generation
    pub port: u16,
    pub country: Option<String>,
    pub exit_ip: Option<String>,
    pub tcp_median_ms: Option<f64>,
    pub target_median_ms: Option<f64>,
    /// Fraction of target sites reachable through this ProxyIP (0..=1).
    pub success_rate: f64,
    /// Stored score, kept for display/diagnostics. Combine recomputes
    /// suitability from raw facts and never reads this (a stale
    /// latency-based score must not leak into ranking).
    #[allow(dead_code)]
    pub score: f64,
}

/// One ranked entry x exit combination with an explained estimate.
#[derive(Debug, Clone)]
pub struct Combination {
    pub entry_ip: String,
    pub entry_port: u16,
    pub colo: Option<String>,
    pub colo_note: Option<String>,
    pub entry_median_ms: f64,
    pub entry_p95_ms: Option<f64>,
    pub exit_host: String,
    pub exit_country: Option<String>,
    pub exit_ip: Option<String>,
    pub est_total_ms: f64,
    pub score: f64,
    pub bottleneck: String,
}

/// Combine top entries x top exits into ranked combinations (v0.6.8).
///
/// Ranking is driven by the measured entry (median/p95/verified/WS are
/// already folded into the entry score). The exit contributes only
/// suitability: reachable, target success rate, egress country
/// (SG/JP/KR preferred, HK caution, CN heavily penalized). Locally
/// measured ProxyIP latency is deliberately NOT added: it measures
/// user -> ProxyIP, not the Worker -> ProxyIP leg of the real route.
///
/// `est_total_ms` = measured entry median + a coarse geography tier
/// for colo region -> exit region (labelled estimate, not measured);
/// with unknown geography it is the entry median alone. True
/// end-to-end latency is whatever the imported node measures.
pub fn combine(entries: &[EntryCand], exits: &[ExitCand], top: usize) -> Vec<Combination> {
    let mut out = Vec::new();
    for e in entries.iter().take(10) {
        for x in exits.iter().take(10) {
            // Availability gate only: the ProxyIP must have answered
            // locally (TCP or a target probe). Its local latency
            // magnitude is irrelevant to the combined route.
            if x.tcp_median_ms.is_none() && x.target_median_ms.is_none() {
                continue;
            }
            // Recompute suitability from raw facts so a stale stored
            // score (old latency-based model) cannot leak local
            // latency back into the ranking.
            let exit_suitability = exit_score(
                x.tcp_median_ms,
                x.target_median_ms,
                x.success_rate,
                x.country.as_deref(),
            );
            let distance = region_distance_estimate_ms(e.colo.as_deref(), x.country.as_deref());
            let est = e.median_ms + distance.unwrap_or(0.0);
            let latency_part = 100.0 * (-est / 320.0).exp();
            let score =
                (0.55 * e.score + 0.30 * exit_suitability + 0.15 * latency_part).clamp(0.0, 100.0);
            let country_note = match x.country.as_deref() {
                Some("CN") => "注意：出口落在 CN，对代理无意义，已重罚排名；",
                Some("HK") => "注意：HK 出口慎用，不建议用于 AI 登录类目标；",
                _ => "",
            };
            let bottleneck = match distance {
                Some(d) => format!(
                    "{country_note}入口实测中位数 {:.0}ms + 出口地区距离估算约 {:.0}ms（{} 落地 → {} 出口，地区距离估算、非实测；本地出口延迟不计入组合），真端到端以节点实连为准",
                    e.median_ms,
                    d,
                    e.colo.as_deref().unwrap_or("未知"),
                    x.country.as_deref().unwrap_or("未知"),
                ),
                None => format!(
                    "{country_note}入口实测中位数 {:.0}ms；出口地区未知、无距离估算（本地出口延迟不计入组合），真端到端以节点实连为准",
                    e.median_ms,
                ),
            };
            out.push(Combination {
                entry_ip: e.ip.clone(),
                entry_port: e.port,
                colo: e.colo.clone(),
                colo_note: e.colo_note.clone(),
                entry_median_ms: e.median_ms,
                entry_p95_ms: e.p95_ms,
                exit_host: x.host.clone(),
                exit_country: x.country.clone(),
                exit_ip: x.exit_ip.clone(),
                est_total_ms: est,
                score,
                bottleneck,
            });
        }
    }
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    // Keep diversity: at most 2 combos per exit host in the top list.
    let mut kept: Vec<Combination> = Vec::new();
    for c in out {
        let same_exit = kept.iter().filter(|k| k.exit_host == c.exit_host).count();
        if same_exit < 2 {
            kept.push(c);
        }
        if kept.len() >= top {
            break;
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_odd_even_empty() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), Some(2.5));
    }

    #[test]
    fn p95_nearest_rank() {
        assert_eq!(p95(&[]), None);
        let v: Vec<f64> = (1..=100).map(|i| i as f64).collect();
        assert_eq!(p95(&v), Some(95.0));
        assert_eq!(p95(&[10.0]), Some(10.0));
    }

    #[test]
    fn decimate_bounds_points_and_keeps_ends() {
        let v: Vec<i32> = (0..10_000).collect();
        let d = decimate(&v, 200);
        assert!(d.len() <= 201);
        assert_eq!(d.first(), Some(&0));
        assert_eq!(d.last(), Some(&9_999));
        assert_eq!(decimate(&[1, 2], 200), vec![1, 2]);
    }

    #[test]
    fn jitter_stddev() {
        assert_eq!(jitter(&[]), None);
        assert_eq!(jitter(&[10.0]), Some(0.0));
        let j = jitter(&[10.0, 20.0]).unwrap();
        assert!((j - 5.0).abs() < 1e-9);
    }

    #[test]
    fn exit_score_country_and_success() {
        let sg = exit_score(Some(60.0), Some(150.0), 1.0, Some("SG"));
        let hk = exit_score(Some(60.0), Some(150.0), 1.0, Some("HK"));
        let dead = exit_score(None, None, 0.0, None);
        assert!(sg > hk, "sg={sg} hk={hk}");
        assert!(dead < 5.0);
        assert!((0.0..=100.0).contains(&sg));
    }

    #[test]
    fn combine_ranks_and_explains() {
        let entries = vec![
            EntryCand {
                ip: "192.0.2.1".into(),
                port: 443,
                colo: Some("NRT".into()),
                colo_note: None,
                median_ms: 40.0,
                p95_ms: Some(90.0),
                score: 90.0,
            },
            EntryCand {
                ip: "192.0.2.2".into(),
                port: 443,
                colo: Some("SIN".into()),
                colo_note: None,
                median_ms: 120.0,
                p95_ms: Some(90.0),
                score: 60.0,
            },
        ];
        let exits = vec![
            ExitCand {
                host: "proxyip.sg.example".into(),
                port: 443,
                country: Some("SG".into()),
                exit_ip: None,
                tcp_median_ms: Some(60.0),
                target_median_ms: Some(160.0),
                success_rate: 1.0,
                score: 85.0,
            },
            ExitCand {
                host: "proxyip.us.example".into(),
                port: 443,
                country: Some("US".into()),
                exit_ip: None,
                tcp_median_ms: Some(180.0),
                target_median_ms: Some(420.0),
                success_rate: 0.75,
                score: 50.0,
            },
            ExitCand {
                host: "dead.example".into(),
                port: 443,
                country: None,
                exit_ip: None,
                tcp_median_ms: None,
                target_median_ms: None,
                success_rate: 0.0,
                score: 0.0,
            },
        ];
        let combos = combine(&entries, &exits, 5);
        assert_eq!(combos.len(), 4);
        assert_eq!(combos[0].entry_ip, "192.0.2.1");
        assert_eq!(combos[0].exit_country.as_deref(), Some("SG"));
        // est = entry 40 + NRT(EA) -> SG(SEA) distance tier 60 = 100.
        // Local exit latency (tcp 60 / target 160) must NOT be added.
        assert!((combos[0].est_total_ms - 100.0).abs() < 0.01);
        assert!(combos[0].bottleneck.contains("地区距离估算"));
        assert!(combos[0].bottleneck.contains("本地出口延迟不计入"));
        assert!(combine(&[], &exits, 5).is_empty());
    }

    #[test]
    fn local_exit_latency_does_not_change_combine() {
        // Field case v0.6.8: local exit leg measured 1003ms and the old
        // model estimated 1053ms total, while the node ran at 216ms
        // end-to-end. Local latency must not move estimate or ranking.
        let entries = vec![EntryCand {
            ip: "192.0.2.1".into(),
            port: 443,
            colo: Some("HKG".into()),
            colo_note: None,
            median_ms: 50.0,
            p95_ms: Some(53.0),
            score: 80.0,
        }];
        let mk_exit = |tcp: f64, target: f64| ExitCand {
            host: "proxyip.sg.example".into(),
            port: 443,
            country: Some("SG".into()),
            exit_ip: None,
            tcp_median_ms: Some(tcp),
            target_median_ms: Some(target),
            success_rate: 1.0,
            // Even a stale latency-based stored score must not leak in.
            score: 5.0,
        };
        let fast_local = combine(&entries, &[mk_exit(30.0, 80.0)], 5);
        let slow_local = combine(&entries, &[mk_exit(1003.0, 1400.0)], 5);
        assert_eq!(fast_local.len(), 1);
        assert_eq!(slow_local.len(), 1);
        // HKG(EA) -> SG(SEA) tier 60: est = 50 + 60 either way.
        assert!((fast_local[0].est_total_ms - 110.0).abs() < 0.01);
        assert!((slow_local[0].est_total_ms - fast_local[0].est_total_ms).abs() < 0.01);
        assert!((slow_local[0].score - fast_local[0].score).abs() < 0.01);
        assert!(!slow_local[0].bottleneck.contains("异常慢"));
        // Exit score itself is latency-magnitude blind too.
        assert!(
            (exit_score(Some(30.0), Some(80.0), 1.0, Some("SG"))
                - exit_score(Some(1003.0), Some(1400.0), 1.0, Some("SG")))
            .abs()
                < 0.01
        );
    }

    #[test]
    fn cn_exit_ranks_last_despite_fast_local_latency() {
        let entries = vec![EntryCand {
            ip: "192.0.2.1".into(),
            port: 443,
            colo: Some("HKG".into()),
            colo_note: None,
            median_ms: 50.0,
            p95_ms: Some(53.0),
            score: 80.0,
        }];
        let exits = vec![
            ExitCand {
                host: "proxyip.cn.example".into(),
                port: 443,
                country: Some("CN".into()),
                exit_ip: None,
                tcp_median_ms: Some(10.0),
                target_median_ms: Some(40.0),
                success_rate: 1.0,
                score: 99.0,
            },
            ExitCand {
                host: "proxyip.sg.example".into(),
                port: 443,
                country: Some("SG".into()),
                exit_ip: None,
                tcp_median_ms: Some(900.0),
                target_median_ms: Some(1200.0),
                success_rate: 1.0,
                score: 10.0,
            },
            ExitCand {
                host: "proxyip.hk.example".into(),
                port: 443,
                country: Some("HK".into()),
                exit_ip: None,
                tcp_median_ms: Some(20.0),
                target_median_ms: Some(60.0),
                success_rate: 1.0,
                score: 90.0,
            },
        ];
        let combos = combine(&entries, &exits, 5);
        assert_eq!(combos.len(), 3);
        assert_eq!(combos[0].exit_country.as_deref(), Some("SG"));
        assert_eq!(combos[2].exit_country.as_deref(), Some("CN"));
        assert!(combos[2].bottleneck.contains("出口落在 CN"));
        assert!(combos[1].bottleneck.contains("HK 出口慎用"));
    }

    #[test]
    fn score_prefers_fast_entries() {
        let fast = entry_score(
            35.0,
            Some(60.0),
            Some(5.0),
            Some(70.0),
            Some(45.0),
            true,
            true,
            None,
        );
        let slow = entry_score(
            193.0,
            Some(320.0),
            Some(40.0),
            Some(320.0),
            Some(8.0),
            true,
            true,
            None,
        );
        assert!(fast > slow, "fast={fast} slow={slow}");
        assert!((0.0..=100.0).contains(&fast));
        assert!((0.0..=100.0).contains(&slow));
    }

    #[test]
    fn score_punishes_huge_p95_and_unverified() {
        // User field report: median 57ms but p95 1067ms, TLS/trace failed
        // ranked #1 under the old model. It must now lose badly to a
        // verified entry even with slow TLS/download.
        let lucky_unverified = entry_score(
            57.0,
            Some(1067.0),
            Some(580.0),
            None,
            None,
            false,
            true,
            None,
        );
        let verified_slow = entry_score(
            80.0,
            Some(210.0),
            Some(45.0),
            Some(1240.0),
            Some(1.8),
            true,
            true,
            None,
        );
        assert!(
            verified_slow > lucky_unverified + 20.0,
            "verified {verified_slow} vs unverified {lucky_unverified}"
        );
        // Same median: verified beats unverified, stable beats jittery.
        let v = entry_score(
            60.0,
            Some(90.0),
            Some(8.0),
            Some(120.0),
            Some(20.0),
            true,
            true,
            None,
        );
        let u = entry_score(60.0, Some(90.0), Some(8.0), None, None, false, true, None);
        assert!(v > u + 25.0);
    }

    #[test]
    fn acceptance_dual_gates() {
        // v0.6.3 user decision: median <=130 AND p95 <300, both hard.
        assert!(
            !acceptance_pass(49.0, Some(1067.0)),
            "lucky median, bad tail"
        );
        assert!(acceptance_pass(120.0, Some(250.0)));
        assert!(!acceptance_pass(140.0, Some(200.0)), "median over gate");
        assert!(acceptance_pass(130.0, Some(299.0)));
        assert!(!acceptance_pass(130.0, Some(300.0)), "p95 gate is strict <");
        assert!(!acceptance_pass(80.0, None), "no p95 data, no pass");
        // Scoring follows the gates: same median, pass beats fail.
        let pass = entry_score(
            120.0,
            Some(250.0),
            Some(20.0),
            Some(150.0),
            None,
            true,
            true,
            None,
        );
        let fail = entry_score(
            120.0,
            Some(450.0),
            Some(20.0),
            Some(150.0),
            None,
            true,
            true,
            None,
        );
        assert!(pass > fail + 15.0, "pass {pass} vs fail {fail}");
    }
}

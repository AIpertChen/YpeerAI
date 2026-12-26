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

/// Country preference bonus for exit scoring. SG/JP/KR are preferred for
/// AI-site access from the author's network; HK is penalized and flagged
/// in the UI as not recommended for AI login-class targets.
pub fn country_bonus(country: Option<&str>) -> f64 {
    match country {
        Some("SG") | Some("JP") | Some("KR") => 8.0,
        Some("HK") => -12.0,
        Some(_) => 0.0,
        None => -4.0,
    }
}

/// Exit score 0..=100 from endpoint latency, target-matrix average,
/// target success rate and country preference.
pub fn exit_score(
    tcp_median_ms: Option<f64>,
    target_median_ms: Option<f64>,
    success_rate: f64,
    country: Option<&str>,
) -> f64 {
    let tcp_part = tcp_median_ms
        .map(|m| 100.0 * (-m / 200.0).exp())
        .unwrap_or(0.0);
    let target_part = target_median_ms
        .map(|m| 100.0 * (-m / 350.0).exp())
        .unwrap_or(0.0);
    let base = 0.30 * tcp_part + 0.45 * target_part + 0.25 * (success_rate * 100.0);
    (base + country_bonus(country)).clamp(0.0, 100.0)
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

/// Combine top entries x top exits into ranked combinations.
///
/// Estimate model: the exit target matrix is measured from the user
/// through the ProxyIP, so it already contains the user->ProxyIP leg
/// (approximated by the exit TCP median). The combined route replaces
/// that leg with user->entry, hence:
///   est = entry_median + max(target_median - exit_tcp, 15% of target_median)
/// This is an estimate for ranking, labelled as such in the UI; the
/// acceptance metric remains the measured entry median + p95 gates.
pub fn combine(entries: &[EntryCand], exits: &[ExitCand], top: usize) -> Vec<Combination> {
    let mut out = Vec::new();
    for e in entries.iter().take(10) {
        for x in exits.iter().take(10) {
            let Some(target_median) = x.target_median_ms else {
                continue;
            };
            let exit_leg = (target_median - x.tcp_median_ms.unwrap_or(0.0))
                .max(target_median * 0.15)
                .max(5.0);
            let est = e.median_ms + exit_leg;
            let latency_part = 100.0 * (-est / 320.0).exp();
            let score = (0.35 * e.score + 0.35 * x.score + 0.30 * latency_part).clamp(0.0, 100.0);
            // Honesty gate (v0.6.2): a >500ms estimate is not a normal
            // Top-1 recommendation, whatever its rank.
            let warning = if est > 500.0 {
                format!(
                    "注意：出口段异常慢（约 {exit_leg:.0}ms），预估总延迟 {est:.0}ms，不建议使用；先换出口国家/ProxyIP 或检查目标站可达性。"
                )
            } else {
                String::new()
            };
            let bottleneck = if e.median_ms > exit_leg * 1.5 {
                format!(
                    "短板在入口段：入口中位数 {:.0}ms 占预估总延迟 {:.0}%，换更近入口收益最大",
                    e.median_ms,
                    e.median_ms / est * 100.0
                )
            } else if exit_leg > e.median_ms * 1.5 {
                format!(
                    "短板在出口段：出口到目标约 {:.0}ms 占预估总延迟 {:.0}%，换出口国家/ProxyIP 收益最大",
                    exit_leg,
                    exit_leg / est * 100.0
                )
            } else {
                format!(
                    "两段均衡：入口 {:.0}ms + 出口段 {:.0}ms，无明显短板",
                    e.median_ms, exit_leg
                )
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
                bottleneck: format!("{warning}{bottleneck}"),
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
                score: 85.0,
            },
            ExitCand {
                host: "proxyip.us.example".into(),
                port: 443,
                country: Some("US".into()),
                exit_ip: None,
                tcp_median_ms: Some(180.0),
                target_median_ms: Some(420.0),
                score: 50.0,
            },
            ExitCand {
                host: "dead.example".into(),
                port: 443,
                country: None,
                exit_ip: None,
                tcp_median_ms: None,
                target_median_ms: None,
                score: 0.0,
            },
        ];
        let combos = combine(&entries, &exits, 5);
        assert_eq!(combos.len(), 4);
        assert_eq!(combos[0].entry_ip, "192.0.2.1");
        assert_eq!(combos[0].exit_country.as_deref(), Some("SG"));
        // est = 40 + (160-60) = 140
        assert!((combos[0].est_total_ms - 140.0).abs() < 0.01);
        assert!(combos[0].bottleneck.contains("出口段") || combos[0].bottleneck.contains("均衡"));
        assert!(combine(&[], &exits, 5).is_empty());
    }

    #[test]
    fn combine_warns_when_estimate_over_500ms() {
        // Field case: entry 50ms + SG exit leg 1286ms = 1336ms must be
        // labelled abnormal, not packaged as a normal Top-1.
        let entries = vec![EntryCand {
            ip: "192.0.2.1".into(),
            port: 443,
            colo: None,
            colo_note: Some("重置".into()),
            median_ms: 50.0,
            p95_ms: Some(90.0),
            score: 70.0,
        }];
        let exits = vec![ExitCand {
            host: "proxyip.sg.example".into(),
            port: 443,
            country: Some("SG".into()),
            exit_ip: None,
            tcp_median_ms: Some(50.0),
            target_median_ms: Some(1336.0),
            score: 20.0,
        }];
        let combos = combine(&entries, &exits, 5);
        assert_eq!(combos.len(), 1);
        assert!((combos[0].est_total_ms - 1336.0).abs() < 0.01);
        assert!(combos[0].bottleneck.contains("出口段异常慢"));
        assert!(combos[0].bottleneck.contains("不建议使用"));
        assert_eq!(combos[0].colo_note.as_deref(), Some("重置"));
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

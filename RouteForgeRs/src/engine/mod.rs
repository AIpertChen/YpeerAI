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

/// Jitter: population standard deviation of samples (ms).
/// Recorded for stability only; acceptance uses the median.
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

/// Entry score 0..=100. Lower latency and higher throughput score higher.
/// Weights default to an AI-site browsing scenario; tunable later via settings.
pub fn entry_score(tcp_median_ms: f64, tls_ms: Option<f64>, download_mbps: Option<f64>) -> f64 {
    // 30ms -> ~100, 130ms -> ~55, 300ms -> ~18 (exponential decay).
    let latency_part = 100.0 * (-tcp_median_ms / 180.0).exp();
    let tls_part = tls_ms.map(|t| 100.0 * (-t / 250.0).exp()).unwrap_or(50.0);
    let speed_part = download_mbps
        .map(|s| (s / 50.0 * 100.0).min(100.0))
        .unwrap_or(50.0);
    (0.55 * latency_part + 0.20 * tls_part + 0.25 * speed_part).clamp(0.0, 100.0)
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
    fn score_prefers_fast_entries() {
        let fast = entry_score(35.0, Some(70.0), Some(45.0));
        let slow = entry_score(193.0, Some(320.0), Some(8.0));
        assert!(fast > slow, "fast={fast} slow={slow}");
        assert!((0.0..=100.0).contains(&fast));
        assert!((0.0..=100.0).contains(&slow));
    }
}

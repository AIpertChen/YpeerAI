//! Config text generation (G2 wires this into the GUI copy buttons).
//! The tool only generates text for the user to paste; it never edits
//! the user's client/panel configuration itself.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ExportFormat {
    Edgetunnel,
    V2rayN,
    Clash,
}

impl ExportFormat {
    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Edgetunnel => "edgetunnel 自定义优选",
            ExportFormat::V2rayN => "V2rayN 节点链接",
            ExportFormat::Clash => "Clash 配置片段",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ExportFormat::Edgetunnel => "edgetunnel",
            ExportFormat::V2rayN => "v2rayn",
            ExportFormat::Clash => "clash",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "v2rayn" => ExportFormat::V2rayN,
            "clash" => ExportFormat::Clash,
            _ => ExportFormat::Edgetunnel,
        }
    }
}

/// One measured entry, as needed for export.
#[derive(Debug, Clone)]
pub struct ExportEntry {
    pub ip: String,
    pub port: u16,
    pub colo: Option<String>,
    pub tcp_median_ms: Option<f64>,
}

/// edgetunnel custom-preferred line: `IP:port#RF-COLO-38ms`.
pub fn edgetunnel_line(entry: &ExportEntry) -> String {
    let colo = entry.colo.as_deref().unwrap_or("UNK");
    match entry.tcp_median_ms {
        Some(ms) => format!(
            "{}:{}#RF-{}-{}ms",
            entry.ip,
            entry.port,
            colo,
            ms.round() as i64
        ),
        None => format!("{}:{}#RF-{}", entry.ip, entry.port, colo),
    }
}

pub fn edgetunnel_block(entries: &[ExportEntry]) -> String {
    entries
        .iter()
        .map(edgetunnel_line)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edgetunnel_line_format() {
        let e = ExportEntry {
            ip: "172.64.0.1".into(),
            port: 443,
            colo: Some("NRT".into()),
            tcp_median_ms: Some(38.4),
        };
        assert_eq!(edgetunnel_line(&e), "172.64.0.1:443#RF-NRT-38ms");
        let bare = ExportEntry {
            colo: None,
            tcp_median_ms: None,
            ..e
        };
        assert_eq!(edgetunnel_line(&bare), "172.64.0.1:443#RF-UNK");
    }

    #[test]
    fn format_key_roundtrip() {
        for f in [
            ExportFormat::Edgetunnel,
            ExportFormat::V2rayN,
            ExportFormat::Clash,
        ] {
            assert_eq!(ExportFormat::from_key(f.key()), f);
        }
        assert_eq!(ExportFormat::from_key("nope"), ExportFormat::Edgetunnel);
    }
}

//! Config text generation (G2). The tool only generates text for the
//! user to paste; it never edits the user's client/panel configuration.
//!
//! edgetunnel custom-preferred format verified 2026-12-26 against the
//! edgetunnel documentation/community guides: one `IP:port#remark` per
//! line (port defaults to 443, remark optional), pasted into the panel's
//! custom-preferred (ADD) field.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ExportFormat {
    Edgetunnel,
    V2rayN,
    Clash,
    IpPort,
}

impl ExportFormat {
    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Edgetunnel => "edgetunnel 自定义优选",
            ExportFormat::V2rayN => "V2rayN 节点链接",
            ExportFormat::Clash => "Clash 配置片段",
            ExportFormat::IpPort => "IP:端口 列表",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ExportFormat::Edgetunnel => "edgetunnel",
            ExportFormat::V2rayN => "v2rayn",
            ExportFormat::Clash => "clash",
            ExportFormat::IpPort => "ipport",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "v2rayn" => ExportFormat::V2rayN,
            "clash" => ExportFormat::Clash,
            "ipport" => ExportFormat::IpPort,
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

/// Parameters for node-link formats. The UUID comes from the local
/// SQLite settings (persisted locally, clearable; never uploaded).
#[derive(Debug, Clone, Default)]
pub struct ExportParams {
    pub domain: String,
    pub uuid: String,
    pub path: String,
    /// edgetunnel line template with {ip} {port} {colo} {ms} placeholders.
    pub template: String,
}

pub const DEFAULT_TEMPLATE: &str = "{ip}:{port}#RF-{colo}-{ms}ms";

fn remark(entry: &ExportEntry) -> String {
    let colo = entry.colo.as_deref().unwrap_or("UNK");
    match entry.tcp_median_ms {
        Some(ms) => format!("RF-{colo}-{}ms", ms.round() as i64),
        None => format!("RF-{colo}"),
    }
}

/// Render one edgetunnel line from a user-editable template.
pub fn render_template(template: &str, entry: &ExportEntry) -> String {
    let colo = entry.colo.as_deref().unwrap_or("UNK");
    let ms = entry
        .tcp_median_ms
        .map(|v| format!("{}", v.round() as i64))
        .unwrap_or_default();
    template
        .replace("{ip}", &entry.ip)
        .replace("{port}", &entry.port.to_string())
        .replace("{colo}", colo)
        .replace("{ms}", &ms)
        .replace("--", "-")
        .trim_end_matches('-')
        .to_string()
}

pub fn ip_port_block(entries: &[ExportEntry]) -> String {
    entries
        .iter()
        .map(|e| format!("{}:{}", e.ip, e.port))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Percent-encode a query/fragment component (RFC 3986 unreserved kept).
fn pct(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn validate_node_params(params: &ExportParams) -> Result<(String, String, String), String> {
    let domain = params.domain.trim().to_string();
    let uuid = params.uuid.trim().to_string();
    if domain.is_empty() {
        return Err("请填写你的域名（SNI/Host）".to_string());
    }
    if uuid.is_empty() {
        return Err(
            "请填写 UUID（填入后存本机数据库，重启自动回填；不上传、不进仓库）".to_string(),
        );
    }
    let mut path = params.path.trim().to_string();
    if path.is_empty() {
        path = "/".to_string();
    } else if !path.starts_with('/') {
        path = format!("/{path}");
    }
    Ok((domain, uuid, path))
}

/// V2rayN vless:// links: entry IP as address, user domain as SNI/Host,
/// WebSocket + TLS transport (edgetunnel style).
pub fn v2rayn_block(entries: &[ExportEntry], params: &ExportParams) -> Result<String, String> {
    let (domain, uuid, path) = validate_node_params(params)?;
    let lines: Vec<String> = entries
        .iter()
        .map(|e| {
            format!(
                "vless://{uuid}@{}:{}?encryption=none&security=tls&sni={}&fp=chrome&type=ws&host={}&path={}#{}",
                e.ip,
                e.port,
                pct(&domain),
                pct(&domain),
                pct(&path),
                pct(&remark(e)),
            )
        })
        .collect();
    Ok(lines.join("\n"))
}

/// Clash (mihomo) proxies YAML fragment, same transport as V2rayN links.
pub fn clash_block(entries: &[ExportEntry], params: &ExportParams) -> Result<String, String> {
    let (domain, uuid, path) = validate_node_params(params)?;
    let mut out = String::from("proxies:");
    for e in entries {
        out.push_str(&format!(
            "\n  - name: \"{}\"\n    type: vless\n    server: {}\n    port: {}\n    uuid: {}\n    network: ws\n    tls: true\n    udp: false\n    servername: {}\n    ws-opts:\n      path: \"{}\"\n      headers:\n        Host: {}",
            remark(e),
            e.ip,
            e.port,
            uuid,
            domain,
            path,
            domain,
        ));
    }
    Ok(out)
}

/// Generate the export text for a format. Pure function: same inputs,
/// same output (snapshot-tested).
pub fn generate(
    format: ExportFormat,
    entries: &[ExportEntry],
    params: &ExportParams,
) -> Result<String, String> {
    if entries.is_empty() {
        return Err("暂无入口结果：先在入口扫描页跑一轮扫描".to_string());
    }
    match format {
        ExportFormat::Edgetunnel => {
            let template = if params.template.trim().is_empty() {
                DEFAULT_TEMPLATE
            } else {
                params.template.trim()
            };
            Ok(entries
                .iter()
                .map(|e| render_template(template, e))
                .collect::<Vec<_>>()
                .join("\n"))
        }
        ExportFormat::V2rayN => v2rayn_block(entries, params),
        ExportFormat::Clash => clash_block(entries, params),
        ExportFormat::IpPort => Ok(ip_port_block(entries)),
    }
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

    fn sample_entries() -> Vec<ExportEntry> {
        vec![
            ExportEntry {
                ip: "172.64.0.1".into(),
                port: 443,
                colo: Some("NRT".into()),
                tcp_median_ms: Some(38.4),
            },
            ExportEntry {
                ip: "104.16.0.2".into(),
                port: 8443,
                colo: Some("SIN".into()),
                tcp_median_ms: Some(52.0),
            },
        ]
    }

    #[test]
    fn generate_all_formats_snapshot() {
        let entries = sample_entries();
        let params = ExportParams {
            domain: "node.example.com".into(),
            uuid: "00000000-0000-4000-8000-000000000001".into(),
            path: "/ws".into(),
            template: String::new(),
        };
        assert_eq!(
            generate(ExportFormat::Edgetunnel, &entries, &params).unwrap(),
            "172.64.0.1:443#RF-NRT-38ms\n104.16.0.2:8443#RF-SIN-52ms"
        );
        assert_eq!(
            generate(ExportFormat::IpPort, &entries, &params).unwrap(),
            "172.64.0.1:443\n104.16.0.2:8443"
        );
        let vless = generate(ExportFormat::V2rayN, &entries, &params).unwrap();
        assert!(vless.starts_with(
            "vless://00000000-0000-4000-8000-000000000001@172.64.0.1:443?encryption=none&security=tls&sni=node.example.com"
        ));
        assert!(vless.contains("type=ws&host=node.example.com&path=%2Fws#RF-NRT-38ms"));
        let clash = generate(ExportFormat::Clash, &entries, &params).unwrap();
        assert!(clash.starts_with("proxies:\n  - name: \"RF-NRT-38ms\""));
        assert!(clash.contains("server: 104.16.0.2"));
        assert!(clash.contains("servername: node.example.com"));
    }

    #[test]
    fn generate_validation_and_template() {
        let entries = sample_entries();
        // Empty entries and missing node params are explicit errors.
        assert!(generate(ExportFormat::IpPort, &[], &ExportParams::default()).is_err());
        assert!(generate(ExportFormat::V2rayN, &entries, &ExportParams::default()).is_err());
        let params = ExportParams {
            template: "{ip}:{port}#{colo}".into(),
            ..Default::default()
        };
        assert_eq!(
            generate(ExportFormat::Edgetunnel, &entries, &params).unwrap(),
            "172.64.0.1:443#NRT\n104.16.0.2:8443#SIN"
        );
    }

    #[test]
    fn format_key_roundtrip() {
        for f in [
            ExportFormat::Edgetunnel,
            ExportFormat::V2rayN,
            ExportFormat::Clash,
            ExportFormat::IpPort,
        ] {
            assert_eq!(ExportFormat::from_key(f.key()), f);
        }
        assert_eq!(ExportFormat::from_key("nope"), ExportFormat::Edgetunnel);
    }
}

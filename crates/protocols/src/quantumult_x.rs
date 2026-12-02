use std::collections::BTreeMap;

use serde_json::Value;

use crate::helpers::{
    b64_std, first_str, json_bool, json_i64, json_str, normalize_vless_flow_standard,
    parse_plugin_opts, sanitize_conf_token, subscription_userinfo_value, wrap_ipv6,
};
use crate::{ClientProtocolFlag, NodeConfig, ProtocolError, RenderedSubscription, UserSubscriptionInfo};

pub fn render_quantumult_x(
    user: &UserSubscriptionInfo,
    nodes: &[NodeConfig],
) -> Result<RenderedSubscription, ProtocolError> {
    let mut uri_buf = String::new();

    for node in nodes {
        let password = node.resolved_password(&user.uuid);
        let line = match node.node_type.as_str() {
            "shadowsocks" => build_shadowsocks(&password, node),
            "vmess" => build_vmess(&password, node),
            "vless" => build_vless(&password, node),
            "trojan" => build_trojan(&password, node),
            "anytls" => build_anytls(&password, node),
            "socks" => build_socks5(&password, node),
            "http" => build_http(&password, node),
            _ => String::new(),
        };
        uri_buf.push_str(&line);
    }

    let mut headers = BTreeMap::new();
    headers.insert(
        "subscription-userinfo".to_string(),
        subscription_userinfo_value(
            user.upload_bytes,
            user.download_bytes,
            user.total_bytes,
            user.expired_at,
        ),
    );

    Ok(RenderedSubscription {
        protocol: ClientProtocolFlag::QuantumultX,
        content_type: "text/plain".to_string(),
        headers,
        body: b64_std(uri_buf.as_bytes()),
    })
}

fn build_shadowsocks(password: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let addr = wrap_ipv6(&node.host);
    let cipher = json_str(s, "/cipher").unwrap_or("");
    let mut parts = vec![
        format!("shadowsocks={addr}:{}", node.port),
        format!("method={cipher}"),
        format!("password={password}"),
    ];

    if let (Some("obfs"), Some(plugin_opts)) = (json_str(s, "/plugin"), json_str(s, "/plugin_opts"))
    {
        let parsed = parse_plugin_opts(plugin_opts, false);
        if let Some(obfs) = parsed.get("obfs").and_then(Value::as_str) {
            parts.push(format!("obfs={obfs}"));
        }
        if let Some(host) = parsed.get("obfs-host").and_then(Value::as_str) {
            parts.push(format!("obfs-host={host}"));
        }
        if let Some(path) = parsed.get("path").and_then(Value::as_str) {
            parts.push(format!("obfs-uri={path}"));
        }
    }

    apply_common_settings(&mut parts, node);
    format!("{}\r\n", parts.join(","))
}

fn build_vmess(uuid: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let addr = wrap_ipv6(&node.host);
    let cipher = json_str(s, "/cipher").unwrap_or("chacha20-poly1305");
    let mut parts = vec![
        format!("vmess={addr}:{}", node.port),
        format!("method={cipher}"),
        format!("password={uuid}"),
    ];
    apply_transport_settings(&mut parts, s, false);
    apply_common_settings(&mut parts, node);
    format!("{}\r\n", parts.join(","))
}

fn build_vless(uuid: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let addr = wrap_ipv6(&node.host);
    let mut parts = vec![
        format!("vless={addr}:{}", node.port),
        "method=none".to_string(),
        format!("password={uuid}"),
    ];
    apply_transport_settings(&mut parts, s, false);
    if let Some(flow) = json_str(s, "/flow") {
        parts.push(format!("vless-flow={}", normalize_vless_flow_standard(flow)));
    }
    apply_common_settings(&mut parts, node);
    format!("{}\r\n", parts.join(","))
}

fn build_trojan(password: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let addr = wrap_ipv6(&node.host);
    let mut parts = vec![
        format!("trojan={addr}:{}", node.port),
        format!("password={password}"),
    ];
    apply_transport_settings(&mut parts, s, true);
    apply_common_settings(&mut parts, node);
    format!("{}\r\n", parts.join(","))
}

fn build_anytls(password: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let addr = wrap_ipv6(&node.host);
    let mut parts = vec![
        format!("anytls={addr}:{}", node.port),
        format!("password={password}"),
        "udp-relay=true".to_string(),
        format!("tag={}", node.name),
        "over-tls=true".to_string(),
    ];

    if !json_bool(s, "/tls/allow_insecure") {
        parts.push("tls-verification=true".to_string());
    }
    if let Some(sni) = json_str(s, "/tls/server_name") {
        parts.push(format!("tls-host={sni}"));
    }
    format!("{}\r\n", parts.join(","))
}

fn build_socks5(password: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let addr = wrap_ipv6(&node.host);
    let mut parts = vec![
        format!("socks5={addr}:{}", node.port),
        format!("username={password}"),
        format!("password={password}"),
    ];
    apply_transport_settings(&mut parts, s, true);
    apply_common_settings(&mut parts, node);
    format!("{}\r\n", parts.join(","))
}

fn build_http(password: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let addr = wrap_ipv6(&node.host);
    let mut parts = vec![
        format!("http={addr}:{}", node.port),
        format!("username={password}"),
        format!("password={password}"),
    ];
    apply_transport_settings(&mut parts, s, true);
    apply_common_settings(&mut parts, node);
    format!("{}\r\n", parts.join(","))
}

fn apply_transport_settings(parts: &mut Vec<String>, s: &Value, native_tls: bool) {
    let tls_mode = json_i64(s, "/tls").unwrap_or(0);
    let network = json_str(s, "/network").unwrap_or("tcp");
    let is_ws = network == "ws";
    let mut host: Option<String> = None;

    match network {
        "ws" => {
            parts.push(if tls_mode > 0 {
                "obfs=wss".to_string()
            } else {
                "obfs=ws".to_string()
            });
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("obfs-uri={path}"));
            }
            host = json_str(s, "/network_settings/headers/Host").map(ToOwned::to_owned);
        }
        "tcp" => {
            let header_type = json_str(s, "/network_settings/header/type").unwrap_or("tcp");
            if header_type == "http" {
                parts.push("obfs=http".to_string());
                let path = first_str(s, "/network_settings/header/request/path").unwrap_or("/");
                parts.push(format!("obfs-uri={path}"));
                host = first_str(s, "/network_settings/header/request/headers/Host")
                    .map(ToOwned::to_owned);
            } else if tls_mode > 0 {
                parts.push(if native_tls {
                    "over-tls=true".to_string()
                } else {
                    "obfs=over-tls".to_string()
                });
            }
        }
        _ => {}
    }

    match tls_mode {
        2 => {
            if host.is_none() {
                host = json_str(s, "/reality_settings/server_name").map(ToOwned::to_owned);
            }
            if let Some(pbk) = json_str(s, "/reality_settings/public_key") {
                parts.push(format!("reality-base64-pubkey={pbk}"));
            }
            if let Some(sid) = json_str(s, "/reality_settings/short_id") {
                parts.push(format!("reality-hex-shortid={sid}"));
            }
        }
        1 => {
            let allow_insecure = json_bool(s, "/tls_settings/allow_insecure");
            parts.push(format!(
                "tls-verification={}",
                if allow_insecure { "false" } else { "true" }
            ));
            if host.is_none() {
                host = json_str(s, "/tls_settings/server_name").map(ToOwned::to_owned);
            }
        }
        _ => {}
    }

    if let Some(h) = host {
        if native_tls && !is_ws {
            parts.push(format!("tls-host={h}"));
        } else {
            parts.push(format!("obfs-host={h}"));
        }
    }
}

fn apply_common_settings(parts: &mut Vec<String>, node: &NodeConfig) {
    parts.push("fast-open=true".to_string());
    if node.node_type != "http" {
        parts.push("udp-relay=true".to_string());
    }
    parts.push(format!("tag={}", sanitize_conf_token(&node.name)));
}

use std::collections::BTreeMap;

use serde_json::Value;

use crate::helpers::{
    extract_xhttp_host, first_str, json_bool, json_i64, json_str, parse_plugin_opts,
    sanitize_conf_token, subscription_userinfo_value,
};
use crate::{ClientProtocolFlag, NodeConfig, ProtocolError, RenderedSubscription, UserSubscriptionInfo};

pub fn render_loon(
    user: &UserSubscriptionInfo,
    nodes: &[NodeConfig],
) -> Result<RenderedSubscription, ProtocolError> {
    let mut body = String::new();

    for raw_node in nodes {
        let mut node = raw_node.clone();
        node.name = sanitize_conf_token(&node.name);
        node.host = sanitize_conf_token(&node.host);
        let password = node.resolved_password(&user.uuid);
        let line = match node.node_type.as_str() {
            "shadowsocks" => build_shadowsocks(&password, &node),
            "vmess" => build_vmess(&password, &node),
            "trojan" => build_trojan(&password, &node),
            "hysteria" => build_hysteria(&password, &node),
            "vless" => build_vless(&password, &node),
            "anytls" => build_anytls(&password, &node),
            _ => String::new(),
        };
        body.push_str(&line);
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
        protocol: ClientProtocolFlag::Loon,
        content_type: "text/plain".to_string(),
        headers,
        body,
    })
}

fn build_shadowsocks(password: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let cipher = json_str(s, "/cipher").unwrap_or("");
    let mut parts = vec![
        format!("{}=Shadowsocks", node.name),
        node.host.clone(),
        node.port.to_string(),
        cipher.to_string(),
        password.to_string(),
        "fast-open=false".to_string(),
        "udp=true".to_string(),
    ];

    if let (Some("obfs"), Some(plugin_opts)) = (json_str(s, "/plugin"), json_str(s, "/plugin_opts"))
    {
        let parsed = parse_plugin_opts(plugin_opts, false);
        if let Some(obfs) = parsed.get("obfs").and_then(Value::as_str) {
            parts.push(format!("obfs-name={obfs}"));
        }
        if let Some(host) = parsed.get("obfs-host").and_then(Value::as_str) {
            parts.push(format!("obfs-host={host}"));
        }
        if let Some(path) = parsed.get("path").and_then(Value::as_str) {
            parts.push(format!("obfs-uri={path}"));
        }
    }

    parts.retain(|p| !p.is_empty());
    format!("{}\r\n", parts.join(","))
}

fn build_vmess(uuid: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let mut parts = vec![
        format!("{}=vmess", node.name),
        node.host.clone(),
        node.port.to_string(),
        "auto".to_string(),
        uuid.to_string(),
        "fast-open=false".to_string(),
        "udp=true".to_string(),
        "alterId=0".to_string(),
    ];

    if json_bool(s, "/tls") {
        parts.push("over-tls=true".to_string());
        let insecure = json_bool(s, "/tls_settings/allow_insecure");
        parts.push(format!("skip-cert-verify={insecure}"));
        if let Some(sni) = json_str(s, "/tls_settings/server_name") {
            parts.push(format!("tls-name={sni}"));
        }
    }

    match json_str(s, "/network") {
        Some("tcp") => {
            let ht = json_str(s, "/network_settings/header/type").unwrap_or("tcp");
            parts.push(format!("transport={ht}"));
            if let Some(path) = first_str(s, "/network_settings/header/request/path") {
                parts.push(format!("path={path}"));
            }
            if let Some(host) = first_str(s, "/network_settings/header/request/headers/Host") {
                parts.push(format!("host={host}"));
            }
        }
        Some("ws") => {
            parts.push("transport=ws".to_string());
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("path={path}"));
            }
            if let Some(host) = json_str(s, "/network_settings/headers/Host") {
                parts.push(format!("host={host}"));
            }
        }
        Some("grpc") => {
            parts.push("transport=grpc".to_string());
            if let Some(sn) = json_str(s, "/network_settings/serviceName") {
                parts.push(format!("grpc-service-name={sn}"));
            }
        }
        Some("h2") => {
            parts.push("transport=h2".to_string());
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("path={path}"));
            }
            if let Some(host) = first_str(s, "/network_settings/host") {
                parts.push(format!("host={host}"));
            }
        }
        Some("httpupgrade") => {
            parts.push("transport=httpupgrade".to_string());
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("path={path}"));
            }
            if let Some(host) = json_str(s, "/network_settings/headers/Host")
                .or_else(|| json_str(s, "/network_settings/host"))
            {
                parts.push(format!("host={host}"));
            }
        }
        _ => {}
    }

    format!("{}\r\n", parts.join(","))
}

fn build_trojan(password: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let mut parts = vec![
        format!("{}=trojan", node.name),
        node.host.clone(),
        node.port.to_string(),
        password.to_string(),
    ];

    match json_i64(s, "/tls").unwrap_or(1) {
        2 => {
            if let Some(sni) = json_str(s, "/reality_settings/server_name") {
                parts.push(format!("tls-name={sni}"));
            }
            if let Some(pbk) = json_str(s, "/reality_settings/public_key") {
                parts.push(format!("public-key={pbk}"));
            }
            if let Some(sid) = json_str(s, "/reality_settings/short_id") {
                parts.push(format!("short-id={sid}"));
            }
            let insecure = json_bool(s, "/reality_settings/allow_insecure");
            parts.push(format!("skip-cert-verify={insecure}"));
        }
        _ => {
            if let Some(sni) = json_str(s, "/tls_settings/server_name") {
                parts.push(format!("tls-name={sni}"));
            }
            let insecure = json_bool(s, "/tls_settings/allow_insecure");
            parts.push(format!("skip-cert-verify={insecure}"));
        }
    }

    match json_str(s, "/network").unwrap_or("tcp") {
        "ws" => {
            parts.push("transport=ws".to_string());
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("path={path}"));
            }
            if let Some(host) = json_str(s, "/network_settings/headers/Host") {
                parts.push(format!("host={host}"));
            }
        }
        "grpc" => {
            parts.push("transport=grpc".to_string());
            if let Some(sn) = json_str(s, "/network_settings/serviceName") {
                parts.push(format!("grpc-service-name={sn}"));
            }
        }
        "h2" => {
            parts.push("transport=h2".to_string());
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("path={path}"));
            }
            if let Some(host) = first_str(s, "/network_settings/host") {
                parts.push(format!("host={host}"));
            }
        }
        "httpupgrade" => {
            parts.push("transport=httpupgrade".to_string());
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("path={path}"));
            }
            let host = json_str(s, "/network_settings/host").unwrap_or(&node.host);
            parts.push(format!("host={host}"));
        }
        _ => {}
    }

    parts.retain(|p| !p.is_empty());
    format!("{}\r\n", parts.join(","))
}

fn build_vless(password: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let mut parts = vec![
        format!("{}=VLESS", node.name),
        node.host.clone(),
        node.port.to_string(),
        password.to_string(),
        "alterId=0".to_string(),
        "udp=true".to_string(),
    ];

    if let Some(flow) = json_str(s, "/flow") {
        parts.push(format!("flow={flow}"));
    }

    match json_i64(s, "/tls").unwrap_or(0) {
        1 => {
            parts.push("over-tls=true".to_string());
            let insecure = json_bool(s, "/tls_settings/allow_insecure");
            parts.push(format!("skip-cert-verify={insecure}"));
            if let Some(sni) = json_str(s, "/tls_settings/server_name") {
                parts.push(format!("sni={sni}"));
            }
        }
        2 => {
            parts.push("over-tls=true".to_string());
            let insecure = json_bool(s, "/reality_settings/allow_insecure");
            parts.push(format!("skip-cert-verify={insecure}"));
            if let Some(sni) = json_str(s, "/reality_settings/server_name") {
                parts.push(format!("sni={sni}"));
            }
            if let Some(pbk) = json_str(s, "/reality_settings/public_key") {
                parts.push(format!("public-key={pbk}"));
            }
            if let Some(sid) = json_str(s, "/reality_settings/short_id") {
                parts.push(format!("short-id={sid}"));
            }
        }
        _ => {
            parts.push("over-tls=false".to_string());
        }
    }

    match json_str(s, "/network") {
        Some("ws") => {
            parts.push("transport=ws".to_string());
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("path={path}"));
            }
            if let Some(host) = json_str(s, "/network_settings/headers/Host") {
                parts.push(format!("host={host}"));
            }
        }
        Some("grpc") => {
            parts.push("transport=grpc".to_string());
            if let Some(sn) = json_str(s, "/network_settings/serviceName") {
                parts.push(format!("grpc-service-name={sn}"));
            }
        }
        Some("h2") => {
            parts.push("transport=h2".to_string());
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("path={path}"));
            }
            if let Some(host) = first_str(s, "/network_settings/host") {
                parts.push(format!("host={host}"));
            }
        }
        Some("httpupgrade") => {
            parts.push("transport=httpupgrade".to_string());
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("path={path}"));
            }
            let host = json_str(s, "/network_settings/host").unwrap_or(&node.host);
            parts.push(format!("host={host}"));
        }
        Some("xhttp") => {
            parts.push("transport=xhttp".to_string());
            if let Some(path) = json_str(s, "/network_settings/path") {
                parts.push(format!("path={path}"));
            }
            let host = extract_xhttp_host(s).unwrap_or(&node.host);
            parts.push(format!("host={host}"));
            let mode = json_str(s, "/network_settings/mode").unwrap_or("auto");
            parts.push(format!("mode={mode}"));
        }
        _ => {
            parts.push("transport=tcp".to_string());
        }
    }

    parts.retain(|p| !p.is_empty());
    format!("{}\r\n", parts.join(","))
}

fn build_hysteria(password: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    if json_i64(s, "/version").unwrap_or(2) != 2 {
        return String::new();
    }
    let sni_part = json_str(s, "/tls/server_name")
        .map(|sni| format!("sni={sni}"))
        .unwrap_or_else(|| "(null)".to_string());

    let mut parts = vec![
        format!("{}=Hysteria2", node.name),
        node.host.clone(),
        node.port.to_string(),
        password.to_string(),
        sni_part,
    ];
    if json_bool(s, "/tls/allow_insecure") {
        parts.push("skip-cert-verify=true".to_string());
    }
    if json_bool(s, "/obfs/open")
        && let Some(obfs_pw) = json_str(s, "/obfs/password")
    {
        parts.push(format!("salamander-password={obfs_pw}"));
    }
    if let Some(down) = json_i64(s, "/bandwidth/down")
        && down > 0
    {
        parts.push(format!("download-bandwidth={down}"));
    }
    parts.push("udp=true".to_string());
    format!("{}\r\n", parts.join(","))
}

fn build_anytls(password: &str, node: &NodeConfig) -> String {
    let s = &node.protocol_settings;
    let mut parts = vec![
        format!("{}=anytls", node.name),
        node.host.clone(),
        node.port.to_string(),
        password.to_string(),
        "udp=true".to_string(),
    ];
    if let Some(sni) = json_str(s, "/tls/server_name") {
        parts.push(format!("sni={sni}"));
    }
    if json_bool(s, "/tls/allow_insecure") {
        parts.push("skip-cert-verify=true".to_string());
    }
    format!("{}\r\n", parts.join(","))
}

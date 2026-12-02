use std::collections::BTreeMap;

use serde_json::Value;

use crate::helpers::{
    extract_vless_encryption, extract_xhttp_extra, extract_xhttp_host, first_str, json_bool,
    json_i64, json_str, parse_plugin_opts, parse_vless_encryption_parts, sanitize_conf_token,
    string_vec, subscription_userinfo_value, xray_range_to_string,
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
        Some("xhttp") => {
            append_loon_xhttp(&mut parts, s, &node.host);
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
        "xhttp" => {
            append_loon_xhttp(&mut parts, s, &node.host);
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

    if let Some(enc) = parse_vless_encryption_parts(extract_vless_encryption(s)) {
        parts.push(format!("encryption-mode={}", enc.mode));
        parts.push(format!("encryption-rtt={}", enc.rtt));
        parts.push(format!(
            "encryption-public-keys=\"{}\"",
            enc.public_keys.join(".")
        ));
        if !enc.padding.is_empty() {
            parts.push(format!("encryption-padding={}", enc.padding.join(".")));
        }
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
            append_loon_xhttp(&mut parts, s, &node.host);
        }
        _ => {
            parts.push("transport=tcp".to_string());
        }
    }

    parts.retain(|p| !p.is_empty());
    format!("{}\r\n", parts.join(","))
}

fn loon_opt_str<'a>(map: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| map.get(*k))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn loon_opt_val<'a>(map: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .find_map(|k| map.get(*k))
        .filter(|v| !v.is_null())
}

fn loon_opt_bool(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<bool> {
    loon_opt_val(map, keys).and_then(|v| match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|x| x != 0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => None,
        },
        _ => None,
    })
}

fn loon_opt_i64(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<i64> {
    loon_opt_val(map, keys).and_then(|v| match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    })
}

fn append_loon_xmux(
    parts: &mut Vec<String>,
    xmux_val: &Value,
    prefix: &str,
) {
    let Some(map) = xmux_val.as_object() else {
        return;
    };
    for (keys, suffix) in [
        (&["maxConcurrency", "max-concurrency"][..], "max-concurrency"),
        (&["maxConnections", "max-connections"][..], "max-connections"),
        (&["cMaxReuseTimes", "c-max-reuse-times"][..], "max-reuse-times"),
        (
            &["hMaxRequestTimes", "h-max-request-times"][..],
            "http-max-requests",
        ),
        (
            &["hMaxReusableSecs", "h-max-reusable-secs"][..],
            "http-max-reusable-secs",
        ),
    ] {
        if let Some(raw) = loon_opt_val(map, keys)
            && let Some(val) = xray_range_to_string(raw)
        {
            parts.push(format!("{prefix}{suffix}={val}"));
        }
    }
    if let Some(keepalive) = loon_opt_i64(map, &["hKeepAlivePeriod", "h-keep-alive-period"]) {
        parts.push(format!("{prefix}http-keepalive-secs={keepalive}"));
    }
}

fn append_loon_xhttp(parts: &mut Vec<String>, s: &Value, fallback_host: &str) {
    parts.push("transport=xhttp".to_string());
    if let Some(path) = json_str(s, "/network_settings/path") {
        parts.push(format!("path={path}"));
    }
    let host = extract_xhttp_host(s).unwrap_or(fallback_host);
    parts.push(format!("host={host}"));
    let mode = json_str(s, "/network_settings/mode").unwrap_or("auto");
    parts.push(format!("xhttp-mode={mode}"));

    let Some(Value::Object(extra)) = extract_xhttp_extra(s) else {
        return;
    };

    if loon_opt_bool(extra, &["noGRPCHeader", "no-grpc-header"]) == Some(true) {
        parts.push("xhttp-no-grpc-header=true".to_string());
    }
    if loon_opt_bool(extra, &["xPaddingObfsMode", "x-padding-obfs-mode"]) == Some(true) {
        parts.push("xhttp-padding-obfs-mode=true".to_string());
    }

    for (keys, dst) in [
        (&["xPaddingBytes", "x-padding-bytes"][..], "xhttp-padding-bytes"),
        (
            &["scMinPostsIntervalMs", "sc-min-posts-interval-ms"][..],
            "xhttp-min-post-interval-ms",
        ),
        (
            &["scMaxEachPostBytes", "sc-max-each-post-bytes"][..],
            "xhttp-max-post-bytes",
        ),
        (
            &["uplinkChunkSize", "uplink-chunk-size"][..],
            "xhttp-uplink-chunk-size",
        ),
        (
            &["sessionIDLength", "sessionLength", "session-length"][..],
            "xhttp-session-id-length",
        ),
    ] {
        if let Some(raw) = loon_opt_val(extra, keys)
            && let Some(val) = xray_range_to_string(raw)
        {
            parts.push(format!("{dst}={val}"));
        }
    }

    for (keys, dst) in [
        (
            &["xPaddingPlacement", "x-padding-placement"][..],
            "xhttp-padding-placement",
        ),
        (&["xPaddingKey", "x-padding-key"][..], "xhttp-padding-key"),
        (
            &["xPaddingHeader", "x-padding-header"][..],
            "xhttp-padding-header",
        ),
        (
            &["xPaddingMethod", "x-padding-method"][..],
            "xhttp-padding-method",
        ),
        (
            &["uplinkHTTPMethod", "uplink-http-method"][..],
            "xhttp-uplink-method",
        ),
        (
            &["uplinkDataPlacement", "uplink-data-placement"][..],
            "xhttp-uplink-data-placement",
        ),
        (
            &["uplinkDataKey", "uplink-data-key"][..],
            "xhttp-uplink-data-key",
        ),
        (
            &[
                "sessionIDPlacement",
                "sessionPlacement",
                "session-placement",
            ][..],
            "xhttp-session-id-placement",
        ),
        (
            &["sessionIDKey", "sessionKey", "session-key"][..],
            "xhttp-session-id-key",
        ),
        (
            &["sessionIDTable", "sessionTable", "session-table"][..],
            "xhttp-session-id-table",
        ),
        (
            &["seqPlacement", "seq-placement"][..],
            "xhttp-seq-placement",
        ),
        (&["seqKey", "seq-key"][..], "xhttp-seq-key"),
    ] {
        if let Some(v) = loon_opt_str(extra, keys) {
            parts.push(format!("{dst}={v}"));
        }
    }

    if let Some(Value::Object(headers)) = extra.get("headers") {
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("host") {
                continue;
            }
            if let Some(val) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                let safe_k = sanitize_conf_token(k);
                let safe_v = val.replace('"', "\\\"");
                if !safe_k.is_empty() {
                    parts.push(format!("xhttp-header=\"{safe_k}: {safe_v}\""));
                }
            }
        }
    }

    if let Some(xmux) = loon_opt_val(extra, &["xmux", "reuse-settings"]) {
        append_loon_xmux(parts, xmux, "xhttp-xmux-");
    }

    if mode != "stream-one"
        && let Some(Value::Object(dl)) = loon_opt_val(extra, &["downloadSettings", "download-settings"])
    {
        if let Some(srv) = loon_opt_str(dl, &["server", "address"]) {
            parts.push(format!("xhttp-download-server={srv}"));
        }
        if let Some(port) = loon_opt_i64(dl, &["port"])
            && (1..=65535).contains(&port)
        {
            parts.push(format!("xhttp-download-port={port}"));
        }
        let xhttp_sub = dl
            .get("xhttpSettings")
            .or_else(|| dl.get("splithttpSettings"))
            .and_then(Value::as_object);
        let xhttp_extra = xhttp_sub
            .and_then(|x| x.get("extra"))
            .and_then(Value::as_object);

        if let Some(h) = xhttp_sub
            .and_then(|x| loon_opt_str(x, &["host"]))
            .or_else(|| loon_opt_str(dl, &["host"]))
        {
            parts.push(format!("xhttp-download-host={h}"));
        }
        if let Some(p) = xhttp_sub
            .and_then(|x| loon_opt_str(x, &["path"]))
            .or_else(|| loon_opt_str(dl, &["path"]))
        {
            parts.push(format!("xhttp-download-path={p}"));
        }
        if let Some(Value::Object(headers)) = xhttp_sub
            .and_then(|x| x.get("headers"))
            .or_else(|| xhttp_extra.and_then(|e| e.get("headers")))
            .or_else(|| dl.get("headers"))
        {
            for (k, v) in headers {
                if k.eq_ignore_ascii_case("host") {
                    continue;
                }
                if let Some(val) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    let safe_k = sanitize_conf_token(k);
                    let safe_v = val.replace('"', "\\\"");
                    if !safe_k.is_empty() {
                        parts.push(format!("xhttp-download-header=\"{safe_k}: {safe_v}\""));
                    }
                }
            }
        }

        let sec = loon_opt_str(dl, &["security"]).map(|v| v.to_ascii_lowercase());
        let tls_sub = dl
            .get("tlsSettings")
            .or_else(|| dl.get("tls_settings"))
            .and_then(Value::as_object);
        let reality_sub = dl
            .get("realitySettings")
            .or_else(|| dl.get("reality_settings"))
            .and_then(Value::as_object);
        let reality_opts = dl.get("reality-opts").and_then(Value::as_object);

        if sec.as_deref() == Some("reality") || reality_sub.is_some() || reality_opts.is_some() {
            parts.push("xhttp-download-over-tls=true".to_string());
            if let Some(sni) = reality_sub
                .and_then(|r| loon_opt_str(r, &["serverName", "server_name"]))
                .or_else(|| loon_opt_str(dl, &["servername", "sni"]))
            {
                parts.push(format!("xhttp-download-sni={sni}"));
            }
            if let Some(pbk) = reality_sub
                .and_then(|r| loon_opt_str(r, &["publicKey", "public_key"]))
                .or_else(|| reality_opts.and_then(|r| loon_opt_str(r, &["public-key"])))
            {
                parts.push(format!("xhttp-download-public-key=\"{pbk}\""));
            }
            if let Some(sid) = reality_sub
                .and_then(|r| loon_opt_str(r, &["shortId", "short_id"]))
                .or_else(|| reality_opts.and_then(|r| loon_opt_str(r, &["short-id"])))
            {
                parts.push(format!("xhttp-download-short-id={sid}"));
            }
            if let Some(fp) = reality_sub
                .and_then(|r| loon_opt_str(r, &["fingerprint"]))
                .or_else(|| loon_opt_str(dl, &["client-fingerprint"]))
            {
                parts.push(format!("xhttp-download-tls-profile={fp}"));
            }
        } else if sec.as_deref() == Some("tls")
            || tls_sub.is_some()
            || loon_opt_bool(dl, &["tls"]) == Some(true)
        {
            parts.push("xhttp-download-over-tls=true".to_string());
            if let Some(sni) = tls_sub
                .and_then(|t| loon_opt_str(t, &["serverName", "server_name"]))
                .or_else(|| loon_opt_str(dl, &["servername", "sni"]))
            {
                parts.push(format!("xhttp-download-sni={sni}"));
            }
            if let Some(insecure) = tls_sub
                .and_then(|t| loon_opt_bool(t, &["allowInsecure", "allow_insecure"]))
                .or_else(|| loon_opt_bool(dl, &["skip-cert-verify"]))
            {
                parts.push(format!("xhttp-download-skip-cert-verify={insecure}"));
            }
            if let Some(fp) = tls_sub
                .and_then(|t| loon_opt_str(t, &["fingerprint"]))
                .or_else(|| loon_opt_str(dl, &["client-fingerprint"]))
            {
                parts.push(format!("xhttp-download-tls-profile={fp}"));
            }
        }

        if let Some(alpn) = tls_sub
            .and_then(|t| t.get("alpn"))
            .or_else(|| dl.get("alpn"))
            .and_then(|v| string_vec(v, ""))
            .and_then(|mut list| if list.is_empty() { None } else { Some(list.remove(0)) })
        {
            parts.push(format!("xhttp-download-alpn={alpn}"));
        }

        if let Some(dl_xmux) = xhttp_sub
            .and_then(|x| loon_opt_val(x, &["xmux", "reuse-settings"]))
            .or_else(|| xhttp_extra.and_then(|e| loon_opt_val(e, &["xmux", "reuse-settings"])))
            .or_else(|| loon_opt_val(dl, &["xmux", "reuse-settings"]))
        {
            append_loon_xmux(parts, dl_xmux, "xhttp-download-xmux-");
        }
    }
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

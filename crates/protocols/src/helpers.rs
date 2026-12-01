use std::cmp::Ordering;
use std::net::Ipv6Addr;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD as BASE64_STD, URL_SAFE_NO_PAD as BASE64_URL_NOPAD};
use chrono::DateTime;
use md5::{Digest, Md5};
use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value, json};

use crate::ProtocolError;

/// Standard Base64 encoding (`+`, `/`, `=` padding).
pub fn b64_std(data: impl AsRef<[u8]>) -> String {
    BASE64_STD.encode(data.as_ref())
}

/// URL-safe Base64 encoding without `=` padding (`Helper::base64EncodeUrlSafe`).
pub fn b64_url_nopad(data: impl AsRef<[u8]>) -> String {
    BASE64_URL_NOPAD.encode(data.as_ref())
}

/// Exact match for `Helper::getServerKey($timestamp, $length)`:
/// lowercase hex MD5 of `timestamp`, sliced to `length` ASCII hex bytes, standard Base64.
pub fn derive_server_key(created_at_ts: i64, length: usize) -> String {
    let md5_hex = hex::encode(Md5::digest(created_at_ts.to_string().as_bytes()));
    let end = length.min(md5_hex.len());
    b64_std(&md5_hex.as_bytes()[..end])
}

/// Exact match for `Helper::uuidToBase64($uuid, $length)`.
pub fn uuid_to_base64(uuid: &str, length: usize) -> String {
    let bytes = uuid.as_bytes();
    let end = length.min(bytes.len());
    b64_std(&bytes[..end])
}

/// Exact match for `Server::generateServerPassword($user)`:
/// derives `{serverKey}:{userKey}` for Shadowsocks 2022 ciphers, otherwise returns `user_uuid`.
pub fn derive_node_password(
    node_type: &str,
    cipher: Option<&str>,
    created_at_ts: i64,
    user_uuid: &str,
) -> String {
    if !node_type.eq_ignore_ascii_case("shadowsocks") {
        return user_uuid.to_string();
    }

    let (server_key_len, user_key_len) = match cipher.unwrap_or("") {
        "2022-blake3-aes-128-gcm" => (16, 16),
        "2022-blake3-aes-256-gcm" | "2022-blake3-chacha20-poly1305" => (32, 32),
        _ => return user_uuid.to_string(),
    };

    let server_key = derive_server_key(created_at_ts, server_key_len);
    let user_key = uuid_to_base64(user_uuid, user_key_len);
    format!("{server_key}:{user_key}")
}

/// Wraps raw IPv6 literals in `[...]` (`Helper::wrapIPv6`). Already-bracketed IPv6 stays `[...]`.
pub fn wrap_ipv6(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return trimmed.to_string();
    }
    if trimmed.parse::<Ipv6Addr>().is_ok() {
        format!("[{trimmed}]")
    } else {
        trimmed.to_string()
    }
}

/// RFC 3986 percent-encoding matching PHP `rawurlencode()`.
pub fn raw_urlencode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// RFC 1738 query-value encoding matching PHP `urlencode()` / default `http_build_query()`.
pub fn form_urlencode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
            out.push(char::from(b));
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Builds a query string using RFC 1738 encoding (`http_build_query($params)`).
pub fn build_query_rfc1738(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", form_urlencode(k), form_urlencode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Builds a query string using RFC 3986 encoding (`http_build_query($params, '', '&', PHP_QUERY_RFC3986)`).
pub fn build_query_rfc3986(pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", raw_urlencode(k), raw_urlencode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Formats `subscription-userinfo` HTTP header value.
pub fn subscription_userinfo_value(
    upload_bytes: i64,
    download_bytes: i64,
    total_bytes: i64,
    expired_at: Option<i64>,
) -> String {
    let expire_str = expired_at.map(|ts| ts.to_string()).unwrap_or_default();
    format!(
        "upload={upload_bytes}; download={download_bytes}; total={total_bytes}; expire={expire_str}"
    )
}

/// Formats scaled hundredths (e.g. `1050` -> `"10.5"`, `1000` -> `"10"`, `1025` -> `"10.25"`),
/// matching PHP `round($val, 2)` stringification using pure integer arithmetic.
pub fn format_hundredths(hundredths: i128) -> String {
    let neg = hundredths < 0;
    let abs = hundredths.unsigned_abs();
    let whole = abs / 100;
    let frac = abs % 100;
    let sign = if neg { "-" } else { "" };
    if frac == 0 {
        format!("{sign}{whole}")
    } else if frac.is_multiple_of(10) {
        format!("{sign}{whole}.{}", frac / 10)
    } else {
        format!("{sign}{whole}.{frac:02}")
    }
}

/// Pure `i128` integer rounding of `(bytes * 100) / unit` (half-up).
pub fn div_round_hundredths(bytes: i64, unit: i64) -> i128 {
    let b = i128::from(bytes);
    let u = i128::from(unit);
    if b >= 0 {
        (b * 100 + u / 2) / u
    } else {
        (b * 100 - u / 2) / u
    }
}

/// Exact integer-only match for `Helper::trafficConvert(bytes)` (zero `f32`/`f64`).
pub fn traffic_convert(bytes: i64) -> String {
    const KB: i64 = 1024;
    const MB: i64 = 1_048_576;
    const GB: i64 = 1_073_741_824;

    if bytes < 0 {
        "0".to_string()
    } else if bytes > GB {
        format!("{} GB", format_hundredths(div_round_hundredths(bytes, GB)))
    } else if bytes > MB {
        format!("{} MB", format_hundredths(div_round_hundredths(bytes, MB)))
    } else if bytes > KB {
        format!("{} KB", format_hundredths(div_round_hundredths(bytes, KB)))
    } else {
        format!("{bytes} B")
    }
}

/// Pure integer GB hundredths (`round(bytes / 1073741824, 2)` * 100) for Surge/Surfboard/Shadowrocket.
pub fn bytes_to_gb_hundredths(bytes: i64) -> i128 {
    div_round_hundredths(bytes, 1_073_741_824)
}

/// Formats a Unix timestamp as `YYYY-MM-DD` (UTC).
pub fn format_date_ymd(timestamp: i64) -> String {
    DateTime::from_timestamp(timestamp, 0)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "1970-01-01".to_string())
}

/// Formats a Unix timestamp as `YYYY-MM-DD HH:MM:SS` (UTC).
pub fn format_datetime_ymdhms(timestamp: i64) -> String {
    DateTime::from_timestamp(timestamp, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| "1970-01-01 00:00:00".to_string())
}

// =============================================================================
// JSON Pointer / Protocol Settings Extractors
// =============================================================================

/// Reads a JSON pointer (e.g. `"/tls_settings/server_name"`) and returns a trimmed non-empty `&str`.
pub fn json_str<'a>(val: &'a Value, pointer: &str) -> Option<&'a str> {
    val.pointer(pointer)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Reads a JSON pointer as `bool`, accepting booleans, integers (`1`/`0`), or `"true"`/`"1"`.
pub fn json_bool(val: &Value, pointer: &str) -> bool {
    match val.pointer(pointer) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true"),
        _ => false,
    }
}

/// Reads a JSON pointer as `i64`, accepting integer numbers or numeric strings.
pub fn json_i64(val: &Value, pointer: &str) -> Option<i64> {
    match val.pointer(pointer) {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        Some(Value::Bool(b)) => Some(i64::from(*b)),
        _ => None,
    }
}

/// Picks a string from either a string value or the first element of a string array.
pub fn first_str<'a>(val: &'a Value, pointer: &str) -> Option<&'a str> {
    match val.pointer(pointer) {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim()),
        Some(Value::Array(arr)) => arr
            .iter()
            .find_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        _ => None,
    }
}

/// Collects a string or string-array at `pointer` into `Vec<String>`.
pub fn string_vec(val: &Value, pointer: &str) -> Option<Vec<String>> {
    match val.pointer(pointer) {
        Some(Value::Array(arr)) => {
            let items: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            if items.is_empty() { None } else { Some(items) }
        }
        Some(Value::String(s)) if !s.trim().is_empty() => Some(
            s.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(ToOwned::to_owned)
                .collect(),
        ),
        _ => None,
    }
}

/// Extracts ALPN list from `protocol_settings` (`alpn`, `tls.alpn`, or `tls_settings.alpn`).
pub fn extract_alpn(settings: &Value) -> Option<Vec<String>> {
    string_vec(settings, "/alpn")
        .or_else(|| string_vec(settings, "/tls/alpn"))
        .or_else(|| string_vec(settings, "/tls_settings/alpn"))
}

/// Resolves uTLS client fingerprint (`Helper::getTlsFingerprint`).
pub fn get_tls_fingerprint(settings: &Value) -> Option<String> {
    let utls = settings.get("utls")?;
    if !json_bool(utls, "/enabled") {
        return None;
    }
    let fp = json_str(utls, "/fingerprint").unwrap_or("chrome");
    if fp.eq_ignore_ascii_case("random") {
        Some("chrome".to_string())
    } else {
        Some(fp.to_string())
    }
}

/// Normalizes ECH settings (`Helper::normalizeEchSettings`).
pub fn normalize_ech(ech: Option<&Value>) -> Option<NormalizedEch> {
    let ech_val = ech?;
    if !json_bool(ech_val, "/enabled") {
        return None;
    }
    Some(NormalizedEch {
        config: json_str(ech_val, "/config").map(ToOwned::to_owned),
        query_server_name: json_str(ech_val, "/query_server_name").map(ToOwned::to_owned),
    })
}

#[derive(Debug, Clone)]
pub struct NormalizedEch {
    pub config: Option<String>,
    pub query_server_name: Option<String>,
}

/// Strips PEM `-----BEGIN ECH CONFIGS-----` markers and whitespace (`Helper::toMihomoEchConfig`).
pub fn to_mihomo_ech_config(config: Option<&str>) -> Option<String> {
    let raw = config?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with("-----BEGIN") {
        let start_marker = "-----BEGIN ECH CONFIGS-----";
        let end_marker = "-----END ECH CONFIGS-----";
        let start_idx = raw.find(start_marker)? + start_marker.len();
        let rest = &raw[start_idx..];
        let end_idx = rest.find(end_marker)?;
        let body: String = rest[..end_idx]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        return if body.is_empty() { None } else { Some(body) };
    }
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty() {
        None
    } else {
        Some(compact)
    }
}

/// Parses semicolon-delimited plugin options (`obfs=http;obfs-host=bing.com;tls`).
pub fn parse_plugin_opts(opts: &str, allow_bare_flags: bool) -> Map<String, Value> {
    let mut map = Map::new();
    for part in opts.split(';') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                map.insert(key.to_string(), Value::String(v.trim().to_string()));
            }
        } else if allow_bare_flags {
            map.insert(trimmed.to_string(), Value::Bool(true));
        }
    }
    map
}

// =============================================================================
// Version Comparison & Regex Group Helpers (Clash / Mihomo / Stash / SingBox)
// =============================================================================

/// Compares dot-separated version strings numerically (`"1.12.0"` > `"1.9.5"`, `"2592"` > `"1993"`).
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let parse_parts = |s: &str| -> Vec<u64> {
        let cleaned = s.trim().trim_start_matches(['v', 'V']);
        cleaned
            .split(['.', '-', '_'])
            .map(|seg| {
                let digits: String = seg.chars().take_while(char::is_ascii_digit).collect();
                digits.parse::<u64>().unwrap_or(0)
            })
            .collect()
    };
    let pa = parse_parts(a);
    let pb = parse_parts(b);
    let max_len = pa.len().max(pb.len());
    for idx in 0..max_len {
        let va = pa.get(idx).copied().unwrap_or(0);
        let vb = pb.get(idx).copied().unwrap_or(0);
        match va.cmp(&vb) {
            Ordering::Equal => continue,
            non_eq => return non_eq,
        }
    }
    Ordering::Equal
}

/// Parses a PHP-style delimited regex (`/pattern/i`, `~pattern~u`, `#pattern#`) into a Rust `Regex`.
pub fn parse_delimited_regex(expr: &str) -> Option<Regex> {
    let trimmed = expr.trim();
    if trimmed.len() < 2 {
        return None;
    }
    let mut chars = trimmed.chars();
    let delim = chars.next()?;
    if !matches!(delim, '/' | '~' | '#' | '@' | '%') {
        return None;
    }
    let last_delim_byte = trimmed.rfind(delim)?;
    if last_delim_byte == 0 {
        return None;
    }
    let pattern = &trimmed[delim.len_utf8()..last_delim_byte];
    let flags = &trimmed[last_delim_byte + delim.len_utf8()..];
    if !flags.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }

    let mut builder = RegexBuilder::new(pattern);
    if flags.contains('i') {
        builder.case_insensitive(true);
    }
    if flags.contains('s') {
        builder.dot_matches_new_line(true);
    }
    if flags.contains('m') {
        builder.multi_line(true);
    }
    builder.build().ok()
}

/// Matches a Sing-box `include`/`exclude` pattern (either delimited `/foo/i` or bare `HK|香港`).
pub fn matches_singbox_pattern(pattern: &str, subject: &str) -> bool {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(re) = parse_delimited_regex(trimmed) {
        return re.is_match(subject);
    }
    if let Ok(re) = RegexBuilder::new(trimmed).case_insensitive(true).build() {
        re.is_match(subject)
    } else {
        false
    }
}

/// Strips control characters and comma/semicolon delimiters from line-oriented proxy names & fields (`M15`).
pub fn sanitize_conf_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| !matches!(c, '\r' | '\n' | ',' | ';') && !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

/// Validates and extracts a bare hostname/IP from `subscribe_domain`, rejecting commas, whitespace, or rule-injection payloads (`M15`).
pub fn sanitize_subscribe_domain(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let host_only = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        trimmed.split(':').next().unwrap_or(trimmed)
    }
    .trim();
    if host_only.is_empty() || host_only.len() > 253 {
        return None;
    }
    if host_only.parse::<std::net::IpAddr>().is_ok() {
        return Some(host_only.to_string());
    }
    if host_only.starts_with('.')
        || host_only.ends_with('.')
        || host_only.contains("..")
        || !host_only
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return None;
    }
    Some(host_only.to_string())
}

fn replace_app_name_in_value(val: &mut Value, app_name: &str) {
    match val {
        Value::String(s) => {
            if s.contains("$app_name") {
                *s = s.replace("$app_name", app_name);
            }
        }
        Value::Array(items) => {
            for item in items {
                replace_app_name_in_value(item, app_name);
            }
        }
        Value::Object(map) => {
            let entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
            for (k, mut v) in entries {
                let new_k = if k.contains("$app_name") {
                    k.replace("$app_name", app_name)
                } else {
                    k
                };
                replace_app_name_in_value(&mut v, app_name);
                map.insert(new_k, v);
            }
        }
        _ => {}
    }
}

/// Shared YAML template merger for `Clash`, `ClashMeta`, and `Stash`.
pub fn render_clash_family_yaml(
    template_yaml: &str,
    app_name: &str,
    subscribe_domain: Option<&str>,
    built_proxies: Vec<Value>,
    proxy_names: &[String],
) -> Result<String, ProtocolError> {
    let mut config: Value = serde_saphyr::from_str(template_yaml)
        .map_err(|err| ProtocolError::TemplateParse(format!("YAML parse error: {err}")))?;

    let root = config
        .as_object_mut()
        .ok_or_else(|| ProtocolError::TemplateParse("YAML root must be a mapping".to_string()))?;

    // Merge proxies
    let mut merged_proxies = match root.get("proxies") {
        Some(Value::Array(existing)) => existing.clone(),
        _ => Vec::new(),
    };
    merged_proxies.extend(built_proxies);
    root.insert("proxies".to_string(), Value::Array(merged_proxies));

    // Populate proxy-groups (supporting delimited regex filters or full node append)
    if let Some(Value::Array(groups)) = root.get_mut("proxy-groups") {
        let mut retained_groups = Vec::with_capacity(groups.len());
        for mut group in std::mem::take(groups) {
            if let Some(group_obj) = group.as_object_mut() {
                let current_items: Vec<String> = match group_obj.get("proxies") {
                    Some(Value::Array(arr)) => arr
                        .iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect(),
                    _ => Vec::new(),
                };

                let mut is_regex_filtered = false;
                let mut next_items: Vec<String> = current_items.clone();

                for src in &current_items {
                    if let Some(re) = parse_delimited_regex(src) {
                        is_regex_filtered = true;
                        next_items.retain(|item| item != src);
                        for dst in proxy_names {
                            if re.is_match(dst) && !next_items.contains(dst) {
                                next_items.push(dst.clone());
                            }
                        }
                    }
                }

                if !is_regex_filtered {
                    next_items.extend(proxy_names.iter().cloned());
                }

                if !next_items.is_empty() {
                    group_obj.insert(
                        "proxies".to_string(),
                        Value::Array(next_items.into_iter().map(Value::String).collect()),
                    );
                    retained_groups.push(group);
                }
            }
        }
        *groups = retained_groups;
    }

    // Prepend `DOMAIN,{subs_domain},DIRECT` only when `subscribe_domain` is a valid safe hostname (`M15`)
    if let Some(host_only) = subscribe_domain.and_then(sanitize_subscribe_domain) {
        let direct_rule = Value::String(format!("DOMAIN,{host_only},DIRECT"));
        match root.get_mut("rules") {
            Some(Value::Array(rules)) => rules.insert(0, direct_rule),
            _ => {
                root.insert("rules".to_string(), json!([direct_rule]));
            }
        }
    }

    // M15: Substitute `$app_name` inside the structured `Value` AST BEFORE YAML serialization!
    replace_app_name_in_value(&mut config, app_name);

    serde_saphyr::to_string(&config)
        .map_err(|err| ProtocolError::Serialize(format!("YAML serialize error: {err}")))
}

// =============================================================================
// Xray-core v26.x Protocol Extractors (VLESS Encryption, ML-DSA-65, XHTTP, Finalmask)
// =============================================================================

/// Resolves VLESS client `encryption` string (`"none"` when disabled or blank).
pub fn extract_vless_encryption(s: &Value) -> &str {
    if json_bool(s, "/encryption/enabled") {
        json_str(s, "/encryption/encryption")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("none")
    } else {
        "none"
    }
}

/// Resolves REALITY post-quantum ML-DSA-65 verification key (`mldsa65Verify` -> `pqv`).
pub fn extract_reality_mldsa65_verify(s: &Value) -> Option<&str> {
    json_str(s, "/reality_settings/mldsa65Verify")
        .or_else(|| json_str(s, "/reality_settings/mldsa65_verify"))
        .or_else(|| json_str(s, "/reality_settings/pqv"))
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// Resolves optional REALITY `spider_x` / `spiderX` path.
pub fn extract_reality_spider_x(s: &Value) -> Option<&str> {
    json_str(s, "/reality_settings/spider_x")
        .or_else(|| json_str(s, "/reality_settings/spiderX"))
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// Resolves XHTTP host from `/network_settings/host` or `/network_settings/headers/Host`.
pub fn extract_xhttp_host(s: &Value) -> Option<&str> {
    json_str(s, "/network_settings/host")
        .or_else(|| json_str(s, "/network_settings/headers/Host"))
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// Resolves non-empty XHTTP `extra` JSON object/array from `/network_settings/extra`.
pub fn extract_xhttp_extra(s: &Value) -> Option<&Value> {
    let extra = s.pointer("/network_settings/extra")?;
    match extra {
        Value::Object(map) if !map.is_empty() => Some(extra),
        Value::Array(arr) if !arr.is_empty() => Some(extra),
        _ => None,
    }
}

/// Serializes non-empty Xray v26 `finalmask` config into compact JSON for share-link `fm` parameter.
pub fn extract_finalmask_json(s: &Value) -> Option<String> {
    let fm = s
        .get("finalmask")
        .or_else(|| s.pointer("/network_settings/finalmask"))?;
    match fm {
        Value::Object(map) if !map.is_empty() => serde_json::to_string(fm).ok(),
        Value::Array(arr) if !arr.is_empty() => serde_json::to_string(fm).ok(),
        _ => None,
    }
}

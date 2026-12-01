use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use tokio::net::lookup_host;
use url::Url;

use crate::error::{AppError, AppResult};

// =============================================================================
// 1. JWT Secret Validation (`C1`)
// =============================================================================

const FORBIDDEN_JWT_SECRETS: &[&str] = &[
    "please-change-this-32-byte-jwt-secret-key",
    "replace-with-random-secret-at-least-32-chars",
    "change-me-please-at-least-32-bytes-long",
    "0123456789abcdef0123456789abcdef",
    "secret",
    "changeme",
    "xboard_secure_password",
];

/// Validates that `JWT_SECRET` is at least 32 bytes long, not a known placeholder,
/// and contains sufficient byte diversity (`>= 8` distinct byte values).
pub fn validate_jwt_secret_strength(secret: &str) -> Result<(), String> {
    let trimmed = secret.trim();
    if trimmed.len() < 32 {
        return Err("JWT_SECRET must be at least 32 bytes long".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if FORBIDDEN_JWT_SECRETS.contains(&lower.as_str())
        || lower.starts_with("please-change")
        || lower.starts_with("please_change")
        || lower.starts_with("replace-with")
        || lower.starts_with("replace_with")
        || lower.contains("change-me")
        || lower.contains("change_me")
        || lower.contains("changeme")
        || lower.contains("replace-me")
        || lower.contains("replace_me")
    {
        return Err("JWT_SECRET uses an insecure placeholder value; generate a random secret (e.g. `openssl rand -hex 32`)".to_string());
    }
    let distinct: HashSet<u8> = trimmed.bytes().collect();
    if distinct.len() < 8 {
        return Err("JWT_SECRET has insufficient entropy (fewer than 8 distinct byte values)".to_string());
    }
    Ok(())
}

// =============================================================================
// 2. Trusted Proxy CIDR & Real Client IP Extraction (`H3`)
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpCidr {
    V4 { network: u32, mask: u32 },
    V6 { network: u128, mask: u128 },
}

impl IpCidr {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (ip_str, prefix_opt) = match trimmed.split_once('/') {
            Some((ip_part, pfx_part)) => (ip_part.trim(), Some(pfx_part.trim().parse::<u8>().ok()?)),
            None => (trimmed, None),
        };
        match ip_str.parse::<IpAddr>().ok()? {
            IpAddr::V4(v4) => {
                let prefix = prefix_opt.unwrap_or(32);
                if prefix > 32 {
                    return None;
                }
                let mask = if prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - prefix)
                };
                Some(Self::V4 {
                    network: u32::from(v4) & mask,
                    mask,
                })
            }
            IpAddr::V6(v6) => {
                let prefix = prefix_opt.unwrap_or(128);
                if prefix > 128 {
                    return None;
                }
                let mask = if prefix == 0 {
                    0
                } else {
                    u128::MAX << (128 - prefix)
                };
                Some(Self::V6 {
                    network: u128::from(v6) & mask,
                    mask,
                })
            }
        }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let canonical = match ip {
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => IpAddr::V4(v4),
                None => IpAddr::V6(v6),
            },
            other => other,
        };
        match (*self, canonical) {
            (Self::V4 { network, mask }, IpAddr::V4(v4)) => (u32::from(v4) & mask) == network,
            (Self::V6 { network, mask }, IpAddr::V6(v6)) => (u128::from(v6) & mask) == network,
            _ => false,
        }
    }
}

pub fn parse_trusted_proxy_cidrs(raw_csv: &str) -> Vec<IpCidr> {
    raw_csv
        .split(',')
        .filter_map(IpCidr::parse)
        .collect()
}

pub fn is_trusted_proxy(ip: IpAddr, trusted_proxies: &[IpCidr]) -> bool {
    trusted_proxies.iter().any(|cidr| cidr.contains(ip))
}

/// Resolves the authentic client IP:
/// - If `peer_ip` is NOT in `trusted_proxies` (including when `trusted_proxies` is empty),
///   `X-Forwarded-For` and `X-Real-IP` are strictly ignored!
/// - When `peer_ip` IS a trusted proxy, walks `X-Forwarded-For` right-to-left and returns
///   the rightmost valid IP that is NOT in `trusted_proxies`, falling back to `X-Real-IP` or `peer_ip`.
pub fn resolve_trusted_client_ip(
    peer_ip: Option<IpAddr>,
    xff_header: Option<&str>,
    x_real_ip_header: Option<&str>,
    trusted_proxies: &[IpCidr],
) -> Option<String> {
    let peer = peer_ip?;
    if !is_trusted_proxy(peer, trusted_proxies) {
        return Some(peer.to_string());
    }

    if let Some(xff) = xff_header {
        let hops: Vec<IpAddr> = xff
            .split(',')
            .filter_map(|part| part.trim().parse::<IpAddr>().ok())
            .collect();
        for hop in hops.iter().rev() {
            if !is_trusted_proxy(*hop, trusted_proxies) {
                return Some(hop.to_string());
            }
        }
        if let Some(first) = hops.first() {
            return Some(first.to_string());
        }
    }

    if let Some(real_ip) = x_real_ip_header
        .map(str::trim)
        .and_then(|s| s.parse::<IpAddr>().ok())
    {
        return Some(real_ip.to_string());
    }

    Some(peer.to_string())
}

/// Resolves `"http"` or `"https"` scheme, trusting `X-Forwarded-Proto` ONLY when `peer_ip` is in `trusted_proxies`.
pub fn resolve_trusted_scheme(
    peer_ip: Option<IpAddr>,
    xfp_header: Option<&str>,
    trusted_proxies: &[IpCidr],
) -> &'static str {
    if let Some(peer) = peer_ip
        && is_trusted_proxy(peer, trusted_proxies)
        && let Some(raw_proto) = xfp_header
        && let Some(first) = raw_proto.split(',').next()
    {
        match first.trim().to_ascii_lowercase().as_str() {
            "https" => return "https",
            "http" => return "http",
            _ => {}
        }
    }
    "http"
}

// =============================================================================
// 3. Outbound SSRF & Public URL Validation (`H10`)
// =============================================================================

pub fn is_forbidden_ssrf_v4(v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    v4.is_unspecified()          // 0.0.0.0/8
        || octets[0] == 0
        || v4.is_loopback()      // 127.0.0.0/8
        || v4.is_private()       // 10/8, 172.16/12, 192.168/16
        || v4.is_link_local()    // 169.254.0.0/16 (AWS/GCP/Azure metadata 169.254.169.254)
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_multicast()
        || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64) // 100.64.0.0/10 CGNAT
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)) // 198.18.0.0/15 benchmark
        || octets[0] >= 240 // Reserved class E
}

pub fn is_forbidden_ssrf_v6(v6: Ipv6Addr) -> bool {
    if let Some(mapped_v4) = v6.to_ipv4_mapped() {
        return is_forbidden_ssrf_v4(mapped_v4);
    }
    let segs = v6.segments();
    v6.is_unspecified()                       // ::
        || v6.is_loopback()                   // ::1
        || v6.is_multicast()                  // ff00::/8
        || (segs[0] & 0xfe00) == 0xfc00       // fc00::/7 Unique Local
        || (segs[0] & 0xffc0) == 0xfe80       // fe80::/10 Link-Local
        || (segs[0] == 0x2001 && segs[1] == 0x0db8) // 2001:db8::/32 Documentation
}

pub fn is_forbidden_ssrf_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ssrf_v4(v4),
        IpAddr::V6(v6) => is_forbidden_ssrf_v6(v6),
    }
}

/// Validates a URL's scheme (`http`/`https`), rejects embedded credentials,
/// and blocks loopback/private/link-local/metadata hostnames & IP literals.
pub fn validate_public_http_url(raw: &str, allow_http: bool) -> AppResult<Url> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed)
        .map_err(|_| AppError::validation("URL 格式不合法"))?;

    match parsed.scheme() {
        "https" => {}
        "http" if allow_http => {}
        _ => {
            return Err(AppError::validation(if allow_http {
                "URL 仅允许 http 或 https 协议"
            } else {
                "URL 必须使用 https 协议"
            }));
        }
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::validation("URL 不允许包含内嵌凭据"));
    }

    let host_str = parsed
        .host_str()
        .ok_or_else(|| AppError::validation("URL 缺少有效主机名"))?;
    let lower_host = host_str.trim_matches(['[', ']']).to_ascii_lowercase();

    if lower_host.is_empty()
        || lower_host == "localhost"
        || lower_host.ends_with(".localhost")
        || lower_host.ends_with(".local")
        || lower_host.ends_with(".internal")
        || lower_host == "metadata.google.internal"
    {
        return Err(AppError::validation("禁止将外部服务 URL 指向本地或内网保留主机"));
    }

    if let Ok(ip) = lower_host.parse::<IpAddr>()
        && is_forbidden_ssrf_ip(ip)
    {
        return Err(AppError::validation("禁止将外部服务 URL 指向内网、回环或元数据 IP 地址"));
    }

    Ok(parsed)
}

/// Validates URL syntax AND resolves DNS via `lookup_host` to prevent DNS-rebinding SSRF to internal IPs.
pub async fn ensure_safe_outbound_url(
    raw: &str,
    allow_http: bool,
    enforce_ssrf: bool,
) -> AppResult<Url> {
    let trimmed = raw.trim();
    if !enforce_ssrf {
        let parsed = Url::parse(trimmed)
            .map_err(|_| AppError::validation("URL 格式不合法"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(AppError::validation("URL 仅允许 http 或 https 协议"));
        }
        return Ok(parsed);
    }

    let parsed = validate_public_http_url(trimmed, allow_http)?;
    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::validation("URL 缺少有效主机名"))?
        .trim_matches(['[', ']']);
    let port = parsed.port_or_known_default().unwrap_or(443);

    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_forbidden_ssrf_ip(ip) {
            return Err(AppError::validation("禁止访问内网或回环地址"));
        }
        return Ok(parsed);
    }

    let addrs: Vec<SocketAddr> = lookup_host((host, port))
        .await
        .map_err(|_| AppError::business(502, 502, "无法解析目标网关域名"))?
        .collect();
    if addrs.is_empty() {
        return Err(AppError::business(502, 502, "目标网关域名无有效解析记录"));
    }
    for addr in addrs {
        if is_forbidden_ssrf_ip(addr.ip()) {
            return Err(AppError::validation("目标域名解析到了受禁止的内网或元数据地址"));
        }
    }

    Ok(parsed)
}

// =============================================================================
// 4. Open-Redirect Sanitizer (`H5`)
// =============================================================================

/// Sanitizes a frontend SPA `redirect` target so it can NEVER trigger an open redirect
/// or inject extra query/fragment parameters. Returns a clean relative path segment (default `"dashboard"`).
pub fn sanitize_relative_redirect(raw: Option<&str>) -> String {
    let Some(s) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return "dashboard".to_string();
    };
    let stripped = s
        .strip_prefix("#/")
        .or_else(|| s.strip_prefix('#'))
        .unwrap_or(s)
        .trim_start_matches('/');

    if stripped.is_empty()
        || stripped.len() > 128
        || stripped.contains("://")
        || stripped.contains("//")
        || stripped.contains('\\')
        || stripped.contains("..")
        || stripped.contains('@')
        || stripped.contains(':')
        || !stripped
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_'))
    {
        return "dashboard".to_string();
    }

    stripped.to_string()
}

// =============================================================================
// 5. CSV Formula Injection Defense (`M6`), LIKE Escaper (`M7`) & URI Redactor (`M10`)
// =============================================================================

/// Escapes a CSV cell per RFC 4180 AND neutralizes spreadsheet formula injection (`=`, `+`, `-`, `@`, `\t`, `\r`).
pub fn csv_escape_safe(input: &str) -> String {
    let trimmed_start = input.trim_start_matches(' ');
    let first_byte = trimmed_start.as_bytes().first().copied();
    let is_pure_signed_number = matches!(first_byte, Some(b'-' | b'+'))
        && trimmed_start.len() > 1
        && trimmed_start[1..]
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.');

    let safe_val = if !is_pure_signed_number
        && matches!(
            input.as_bytes().first().copied().or(first_byte),
            Some(b'=' | b'+' | b'-' | b'@' | b'\t' | b'\r')
        ) {
        format!("'{input}")
    } else {
        input.to_string()
    };

    if safe_val.contains(',')
        || safe_val.contains('"')
        || safe_val.contains('\n')
        || safe_val.contains('\r')
        || safe_val.starts_with('\'')
    {
        format!("\"{}\"", safe_val.replace('"', "\"\""))
    } else {
        safe_val
    }
}

/// Escapes SQL `LIKE` / `ILIKE` wildcard metacharacters (`\`, `%`, `_`) for `ESCAPE '\'`.
pub fn escape_like_pattern(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    for ch in input.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Redacts sensitive query parameter values (`token`, `access_token`, `auth_data`, `authorization`,
/// `verify`, `password`, `secret`, `sign`) for safe structured logging.
pub fn redact_uri_query(raw_uri: &str) -> String {
    let Some((path, query)) = raw_uri.split_once('?') else {
        return raw_uri.to_string();
    };
    if query.is_empty() {
        return path.to_string();
    }
    let redacted_pairs: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((k, _)) => {
                let kl = k.trim().to_ascii_lowercase();
                if matches!(
                    kl.as_str(),
                    "token"
                        | "access_token"
                        | "auth_data"
                        | "authorization"
                        | "verify"
                        | "password"
                        | "secret"
                        | "sign"
                ) || kl.ends_with("_token")
                    || kl.ends_with("_key")
                {
                    format!("{k}=[REDACTED]")
                } else {
                    pair.to_string()
                }
            }
            None => pair.to_string(),
        })
        .collect();
    format!("{path}?{}", redacted_pairs.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jwt_secret_strength_rejects_placeholders_and_short_secrets() {
        assert!(validate_jwt_secret_strength("short").is_err());
        assert!(
            validate_jwt_secret_strength("please-change-this-32-byte-jwt-secret-key").is_err()
        );
        assert!(
            validate_jwt_secret_strength("replace-with-random-secret-at-least-32-chars").is_err()
        );
        assert!(validate_jwt_secret_strength("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").is_err());
        assert!(
            validate_jwt_secret_strength(
                "9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c5b4a39281706f5e4d3c2b1a0"
            )
            .is_ok()
        );
    }

    #[test]
    fn trusted_proxy_ip_extraction_prevents_xff_spoofing() {
        let peer_direct: IpAddr = "203.0.113.50".parse().unwrap();
        let peer_proxy: IpAddr = "10.0.0.2".parse().unwrap();
        let trusted = parse_trusted_proxy_cidrs("10.0.0.0/8, 172.16.0.0/12");

        // Untrusted peer spoofing X-Forwarded-For -> ignored, returns peer IP
        assert_eq!(
            resolve_trusted_client_ip(Some(peer_direct), Some("1.2.3.4"), None, &trusted)
                .as_deref(),
            Some("203.0.113.50")
        );

        // Trusted proxy forwarding chain `spoofed, real_client, inner_proxy` -> picks `real_client`
        assert_eq!(
            resolve_trusted_client_ip(
                Some(peer_proxy),
                Some("8.8.8.8, 198.51.100.77, 172.16.1.5"),
                None,
                &trusted
            )
            .as_deref(),
            Some("198.51.100.77")
        );
    }

    #[test]
    fn ssrf_validator_blocks_private_loopback_and_metadata_targets() {
        assert!(validate_public_http_url("http://169.254.169.254/latest/meta-data/", true).is_err());
        assert!(validate_public_http_url("https://127.0.0.1:8080/api", true).is_err());
        assert!(validate_public_http_url("https://10.1.2.3/webhook", true).is_err());
        assert!(validate_public_http_url("https://[::ffff:127.0.0.1]/x", true).is_err());
        assert!(validate_public_http_url("file:///etc/passwd", true).is_err());
        assert!(validate_public_http_url("https://localhost/api", true).is_err());
        assert!(validate_public_http_url("https://api.stripe.com/v1/checkout/sessions", false).is_ok());
    }

    #[test]
    fn redirect_sanitizer_blocks_open_redirects_and_allows_spa_paths() {
        assert_eq!(sanitize_relative_redirect(Some("https://evil.com")), "dashboard");
        assert_eq!(sanitize_relative_redirect(Some("//evil.com/login")), "dashboard");
        assert_eq!(sanitize_relative_redirect(Some("javascript:alert(1)")), "dashboard");
        assert_eq!(sanitize_relative_redirect(Some("dashboard&verify=hijack")), "dashboard");
        assert_eq!(sanitize_relative_redirect(Some("/orders/20261201")), "orders/20261201");
        assert_eq!(sanitize_relative_redirect(Some("#/tickets")), "tickets");
    }

    #[test]
    fn csv_escaper_neutralizes_formula_injection() {
        assert_eq!(
            csv_escape_safe("=cmd|'/c calc'!A0@evil.com"),
            "\"'=cmd|'/c calc'!A0@evil.com\""
        );
        assert_eq!(csv_escape_safe("@SUM(A1:A2)"), "\"'@SUM(A1:A2)\"");
        assert_eq!(csv_escape_safe("-250"), "-250");
        assert_eq!(csv_escape_safe("normal@example.com"), "normal@example.com");
    }

    #[test]
    fn uri_redactor_masks_sensitive_query_tokens() {
        assert_eq!(
            redact_uri_query("/api/v1/server/UniProxy/user?node_id=1&token=secret123"),
            "/api/v1/server/UniProxy/user?node_id=1&token=[REDACTED]"
        );
        assert_eq!(
            redact_uri_query("/api/v1/guest/telegram/webhook?access_token=abcdef"),
            "/api/v1/guest/telegram/webhook?access_token=[REDACTED]"
        );
    }
}

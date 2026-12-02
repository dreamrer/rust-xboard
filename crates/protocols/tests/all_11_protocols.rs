use base64::Engine;
use base64::engine::general_purpose::{STANDARD as BASE64_STD, URL_SAFE_NO_PAD as BASE64_URL_NOPAD};
use serde_json::{Value, json};
use url::Url;
use xboard_protocols::helpers::derive_node_password;
use xboard_protocols::{
    ClientProtocolFlag, NodeConfig, UserSubscriptionInfo, render_subscription,
    render_subscription_structured, resolve_client_info,
};

const USER_UUID: &str = "550e8400-e29b-41d4-a716-446655440000";
const USER_TOKEN: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
const GIB: i64 = 1_073_741_824;

fn sample_user() -> UserSubscriptionInfo {
    UserSubscriptionInfo {
        uuid: USER_UUID.to_string(),
        token: USER_TOKEN.to_string(),
        upload_bytes: 5 * GIB,
        download_bytes: 15 * GIB,
        total_bytes: 100 * GIB,
        // 2027-01-01 00:00:00 UTC
        expired_at: Some(1_798_761_600),
        reset_day: Some(12),
        app_name: "XBoardPro".to_string(),
        app_url: Some("https://panel.xboard.test".to_string()),
        subscribe_url: None,
        subscribe_domain: Some("sub.xboard.test".to_string()),
        show_info_to_server: true,
        show_protocol_to_server: false,
        types_filter: None,
        keywords_filter: None,
        custom_templates: Default::default(),
    }
}

/// Builds a comprehensive multi-protocol node list exercising VLESS (Reality/WS/gRPC),
/// VMess (WS/gRPC), Trojan (WS/Reality-gRPC), Shadowsocks (AEAD+obfs & SS2022),
/// Hysteria2 (Salamander obfs + port hopping), TUIC v5, AnyTLS (ECH + uTLS + ALPN),
/// Socks5 TLS, HTTP TLS, Mieru, and IPv6 host handling.
fn full_protocol_nodes() -> Vec<NodeConfig> {
    vec![
        NodeConfig {
            id: 1,
            name: "HK-VLESS-Reality".to_string(),
            node_type: "vless".to_string(),
            host: "hk-reality.xboard.test".to_string(),
            port: 443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["HK".to_string(), "IEPL".to_string()],
            protocol_settings: json!({
                "tls": 2,
                "network": "tcp",
                "flow": "xtls-rprx-vision",
                "reality_settings": {
                    "server_name": "www.microsoft.com",
                    "public_key": "REALITY_PUB_KEY_12345",
                    "short_id": "a1b2c3d4",
                    "allow_insecure": false
                },
                "utls": {
                    "enabled": true,
                    "fingerprint": "chrome"
                },
                "multiplex": {
                    "enabled": true,
                    "protocol": "smux",
                    "max_connections": 4,
                    "padding": true,
                    "brutal": {
                        "enabled": true,
                        "up_mbps": 100,
                        "down_mbps": 300
                    }
                }
            }),
        },
        NodeConfig {
            id: 2,
            name: "SG-VLESS-WS".to_string(),
            node_type: "vless".to_string(),
            host: "sg-vless.xboard.test".to_string(),
            port: 8443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["SG".to_string()],
            protocol_settings: json!({
                "tls": 1,
                "network": "ws",
                "tls_settings": {
                    "server_name": "sg-sni.xboard.test",
                    "allow_insecure": false,
                    "alpn": ["h2", "http/1.1"],
                    "ech": {
                        "enabled": true,
                        "config": "-----BEGIN ECH CONFIGS-----\nQUFCQkNDRERFRUZG\n-----END ECH CONFIGS-----",
                        "query_server_name": "cloudflare-ech.com"
                    }
                },
                "network_settings": {
                    "path": "/vless-ws",
                    "headers": {
                        "Host": "cdn-sg.xboard.test"
                    }
                },
                "utls": {
                    "enabled": true,
                    "fingerprint": "firefox"
                }
            }),
        },
        NodeConfig {
            id: 3,
            name: "JP-VLESS-gRPC".to_string(),
            node_type: "vless".to_string(),
            host: "2001:db8::8888".to_string(),
            port: 2053,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["JP".to_string()],
            protocol_settings: json!({
                "tls": 1,
                "network": "grpc",
                "tls_settings": {
                    "server_name": "jp-grpc.xboard.test",
                    "allow_insecure": true
                },
                "network_settings": {
                    "serviceName": "vlessGrpcSvc"
                }
            }),
        },
        NodeConfig {
            id: 4,
            name: "US-VMess-WS".to_string(),
            node_type: "vmess".to_string(),
            host: "us-vmess.xboard.test".to_string(),
            port: 443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["US".to_string()],
            protocol_settings: json!({
                "tls": 1,
                "network": "ws",
                "tls_settings": {
                    "server_name": "us-vmess-sni.xboard.test",
                    "allow_insecure": false,
                    "alpn": ["h2", "http/1.1"]
                },
                "network_settings": {
                    "path": "/vmess-ws",
                    "headers": {
                        "Host": "us-cdn.xboard.test"
                    }
                },
                "utls": {
                    "enabled": true,
                    "fingerprint": "safari"
                }
            }),
        },
        NodeConfig {
            id: 5,
            name: "DE-VMess-gRPC".to_string(),
            node_type: "vmess".to_string(),
            host: "de-vmess.xboard.test".to_string(),
            port: 443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["DE".to_string()],
            protocol_settings: json!({
                "tls": 1,
                "network": "grpc",
                "tls_settings": {
                    "server_name": "de-vmess.xboard.test",
                    "allow_insecure": false
                },
                "network_settings": {
                    "serviceName": "vmessGrpcSvc"
                }
            }),
        },
        NodeConfig {
            id: 6,
            name: "TW-Trojan-WS".to_string(),
            node_type: "trojan".to_string(),
            host: "tw-trojan.xboard.test".to_string(),
            port: 443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["TW".to_string()],
            protocol_settings: json!({
                "tls": 1,
                "network": "ws",
                "tls_settings": {
                    "server_name": "tw-trojan-sni.xboard.test",
                    "allow_insecure": false,
                    "alpn": ["http/1.1"]
                },
                "network_settings": {
                    "path": "/trojan-ws",
                    "headers": {
                        "Host": "tw-cdn.xboard.test"
                    }
                },
                "utls": {
                    "enabled": true,
                    "fingerprint": "ios"
                }
            }),
        },
        NodeConfig {
            id: 7,
            name: "KR-Trojan-Reality".to_string(),
            node_type: "trojan".to_string(),
            host: "kr-trojan.xboard.test".to_string(),
            port: 443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["KR".to_string()],
            protocol_settings: json!({
                "tls": 2,
                "network": "grpc",
                "reality_settings": {
                    "server_name": "itunes.apple.com",
                    "public_key": "TROJAN_REALITY_PBK",
                    "short_id": "deadbeef",
                    "allow_insecure": false
                },
                "network_settings": {
                    "serviceName": "trojanGrpcSvc"
                }
            }),
        },
        NodeConfig {
            id: 8,
            name: "HK-SS-Obfs".to_string(),
            node_type: "shadowsocks".to_string(),
            host: "hk-ss.xboard.test".to_string(),
            port: 8388,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["HK".to_string()],
            protocol_settings: json!({
                "cipher": "aes-256-gcm",
                "plugin": "obfs",
                "plugin_opts": "obfs=tls;obfs-host=www.bing.com;path=/ss"
            }),
        },
        NodeConfig {
            id: 9,
            name: "SG-SS2022".to_string(),
            node_type: "shadowsocks".to_string(),
            host: "sg-ss2022.xboard.test".to_string(),
            port: 9388,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["SG".to_string()],
            protocol_settings: json!({
                "cipher": "2022-blake3-aes-256-gcm"
            }),
        },
        NodeConfig {
            id: 10,
            name: "JP-Hysteria2".to_string(),
            node_type: "hysteria".to_string(),
            host: "jp-hy2.xboard.test".to_string(),
            port: 443,
            ports: Some("20000-30000".to_string()),
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["JP".to_string()],
            protocol_settings: json!({
                "version": 2,
                "hop_interval": 30,
                "bandwidth": {
                    "up": 100,
                    "down": 500
                },
                "obfs": {
                    "open": true,
                    "type": "salamander",
                    "password": "hy2_obfs_password_99"
                },
                "tls": {
                    "server_name": "jp-hy2-sni.xboard.test",
                    "allow_insecure": false,
                    "alpn": ["h3"]
                }
            }),
        },
        NodeConfig {
            id: 11,
            name: "UK-TUIC-v5".to_string(),
            node_type: "tuic".to_string(),
            host: "uk-tuic.xboard.test".to_string(),
            port: 8443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["UK".to_string()],
            protocol_settings: json!({
                "version": 5,
                "congestion_control": "bbr",
                "udp_relay_mode": "quic",
                "alpn": ["h3"],
                "tls": {
                    "server_name": "uk-tuic-sni.xboard.test",
                    "allow_insecure": false
                }
            }),
        },
        NodeConfig {
            id: 12,
            name: "US-AnyTLS".to_string(),
            node_type: "anytls".to_string(),
            host: "us-anytls.xboard.test".to_string(),
            port: 443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["US".to_string()],
            protocol_settings: json!({
                "tls": {
                    "server_name": "us-anytls-sni.xboard.test",
                    "allow_insecure": false,
                    "alpn": ["h2"],
                    "ech": {
                        "enabled": true,
                        "config": "RUVGRjAwMTE=",
                        "query_server_name": "ech.xboard.test"
                    }
                },
                "utls": {
                    "enabled": true,
                    "fingerprint": "edge"
                }
            }),
        },
        NodeConfig {
            id: 13,
            name: "HK-Socks5".to_string(),
            node_type: "socks".to_string(),
            host: "hk-socks.xboard.test".to_string(),
            port: 1080,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["HK".to_string()],
            protocol_settings: json!({
                "tls": 1,
                "tls_settings": {
                    "server_name": "hk-socks-sni.xboard.test",
                    "allow_insecure": false
                }
            }),
        },
        NodeConfig {
            id: 14,
            name: "HK-HTTP-TLS".to_string(),
            node_type: "http".to_string(),
            host: "hk-http.xboard.test".to_string(),
            port: 8080,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["HK".to_string()],
            protocol_settings: json!({
                "tls": 1,
                "tls_settings": {
                    "server_name": "hk-http-sni.xboard.test",
                    "allow_insecure": false
                }
            }),
        },
        NodeConfig {
            id: 15,
            name: "JP-Mieru".to_string(),
            node_type: "mieru".to_string(),
            host: "jp-mieru.xboard.test".to_string(),
            port: 2012,
            ports: Some("2012-2020".to_string()),
            password: None,
            created_at: 1_700_000_000,
            tags: vec!["JP".to_string()],
            protocol_settings: json!({
                "transport": "udp"
            }),
        },
    ]
}

fn assert_userinfo_header(headers: &std::collections::BTreeMap<String, String>) {
    let expected = format!(
        "upload={}; download={}; total={}; expire=1798761600",
        5 * GIB,
        15 * GIB,
        100 * GIB
    );
    assert_eq!(headers.get("subscription-userinfo"), Some(&expected));
}

#[test]
fn test_01_clash_classic_yaml_and_fields() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), "ClashForWindows/0.20.39").unwrap();

    assert_eq!(content_type, "text/yaml");
    assert_userinfo_header(&headers);
    assert_eq!(
        headers.get("profile-web-page-url").map(String::as_str),
        Some("https://panel.xboard.test")
    );

    let parsed: Value = serde_saphyr::from_str(&body).expect("Clash YAML must parse cleanly");
    let proxies = parsed["proxies"].as_array().expect("proxies array");

    // Virtual nodes must exist at the top (cloned from first Clash-compatible node `US-VMess-WS`)
    assert_eq!(proxies[0]["name"], "剩余流量：80 GB");
    assert_eq!(proxies[1]["name"], "距离下次重置剩余：12 天");
    assert_eq!(proxies[2]["name"], "套餐到期：2027-01-01");

    let by_name = |name: &str| {
        proxies
            .iter()
            .find(|p| p["name"] == name)
            .unwrap_or_else(|| panic!("missing proxy {name}"))
    };

    // Classic SS + obfs
    let ss = by_name("HK-SS-Obfs");
    assert_eq!(ss["type"], "ss");
    assert_eq!(ss["cipher"], "aes-256-gcm");
    assert_eq!(ss["plugin"], "obfs");
    assert_eq!(ss["plugin-opts"]["mode"], "tls");
    assert_eq!(ss["plugin-opts"]["host"], "www.bing.com");
    assert_eq!(ss["plugin-opts"]["path"], "/ss");

    // SS2022 & VLESS & Hysteria2 must NOT be emitted in Classic Clash
    assert!(proxies.iter().all(|p| p["name"] != "SG-SS2022"));
    assert!(proxies.iter().all(|p| p["name"] != "HK-VLESS-Reality"));
    assert!(proxies.iter().all(|p| p["name"] != "JP-Hysteria2"));

    // VMess WS + TLS + ALPN
    let vmess_ws = by_name("US-VMess-WS");
    assert_eq!(vmess_ws["tls"], true);
    assert_eq!(vmess_ws["servername"], "us-vmess-sni.xboard.test");
    assert_eq!(vmess_ws["alpn"], json!(["h2", "http/1.1"]));
    assert_eq!(vmess_ws["ws-opts"]["path"], "/vmess-ws");
    assert_eq!(vmess_ws["ws-opts"]["headers"]["Host"], "us-cdn.xboard.test");

    // VMess gRPC
    let vmess_grpc = by_name("DE-VMess-gRPC");
    assert_eq!(vmess_grpc["grpc-opts"]["grpc-service-name"], "vmessGrpcSvc");

    // Trojan WS
    let trojan = by_name("TW-Trojan-WS");
    assert_eq!(trojan["sni"], "tw-trojan-sni.xboard.test");
    assert_eq!(trojan["ws-opts"]["path"], "/trojan-ws");

    // Direct rule for subscribe_domain prepended
    let rules = parsed["rules"].as_array().expect("rules array");
    assert_eq!(rules[0], "DOMAIN,sub.xboard.test,DIRECT");
}

#[test]
fn test_02_clash_meta_mihomo_yaml_and_all_subfields() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), "Clash.Meta/v1.19.10").unwrap();

    assert_eq!(content_type, "text/yaml");
    assert_userinfo_header(&headers);

    let parsed: Value = serde_saphyr::from_str(&body).expect("Mihomo YAML must parse cleanly");
    let proxies = parsed["proxies"].as_array().expect("proxies array");
    let by_name = |name: &str| {
        proxies
            .iter()
            .find(|p| p["name"] == name)
            .unwrap_or_else(|| panic!("missing proxy {name}"))
    };

    // VLESS Reality + Vision + uTLS + smux brutal
    let vless_reality = by_name("HK-VLESS-Reality");
    assert_eq!(vless_reality["type"], "vless");
    assert_eq!(vless_reality["flow"], "xtls-rprx-vision");
    assert_eq!(vless_reality["servername"], "www.microsoft.com");
    assert_eq!(
        vless_reality["reality-opts"]["public-key"],
        "REALITY_PUB_KEY_12345"
    );
    assert_eq!(vless_reality["reality-opts"]["short-id"], "a1b2c3d4");
    assert_eq!(vless_reality["client-fingerprint"], "chrome");
    assert_eq!(vless_reality["smux"]["enabled"], true);
    assert_eq!(vless_reality["smux"]["brutal-opts"]["up"], 100);

    // VLESS WS + TLS + ALPN + ECH (PEM stripped)
    let vless_ws = by_name("SG-VLESS-WS");
    assert_eq!(vless_ws["network"], "ws");
    assert_eq!(vless_ws["servername"], "sg-sni.xboard.test");
    assert_eq!(vless_ws["client-fingerprint"], "firefox");
    assert_eq!(vless_ws["alpn"], json!(["h2", "http/1.1"]));
    assert_eq!(vless_ws["ech-opts"]["enable"], true);
    assert_eq!(vless_ws["ech-opts"]["config"], "QUFCQkNDRERFRUZG");
    assert_eq!(
        vless_ws["ech-opts"]["query-server-name"],
        "cloudflare-ech.com"
    );

    // VLESS gRPC
    let vless_grpc = by_name("JP-VLESS-gRPC");
    assert_eq!(vless_grpc["grpc-opts"]["grpc-service-name"], "vlessGrpcSvc");
    assert_eq!(vless_grpc["skip-cert-verify"], true);

    // SS2022 derived `{serverKey}:{userKey}`
    let ss2022 = by_name("SG-SS2022");
    let expected_ss2022_pw = derive_node_password(
        "shadowsocks",
        Some("2022-blake3-aes-256-gcm"),
        1_700_000_000,
        USER_UUID,
    );
    assert!(expected_ss2022_pw.contains(':'));
    assert_eq!(ss2022["password"], expected_ss2022_pw);

    // Hysteria2 Salamander obfs + mport + hop-interval + bandwidth + ALPN
    let hy2 = by_name("JP-Hysteria2");
    assert_eq!(hy2["type"], "hysteria2");
    assert_eq!(hy2["sni"], "jp-hy2-sni.xboard.test");
    assert_eq!(hy2["obfs"], "salamander");
    assert_eq!(hy2["obfs-password"], "hy2_obfs_password_99");
    assert_eq!(hy2["ports"], "20000-30000");
    assert_eq!(hy2["hop-interval"], 30);
    assert_eq!(hy2["up"], 100);
    assert_eq!(hy2["down"], 500);
    assert_eq!(hy2["alpn"], json!(["h3"]));

    // TUIC v5
    let tuic = by_name("UK-TUIC-v5");
    assert_eq!(tuic["type"], "tuic");
    assert_eq!(tuic["uuid"], USER_UUID);
    assert_eq!(tuic["password"], USER_UUID);
    assert_eq!(tuic["sni"], "uk-tuic-sni.xboard.test");
    assert_eq!(tuic["alpn"], json!(["h3"]));
    assert_eq!(tuic["congestion-controller"], "bbr");
    assert_eq!(tuic["udp-relay-mode"], "quic");

    // AnyTLS + ECH + uTLS + ALPN
    let anytls = by_name("US-AnyTLS");
    assert_eq!(anytls["type"], "anytls");
    assert_eq!(anytls["sni"], "us-anytls-sni.xboard.test");
    assert_eq!(anytls["alpn"], json!(["h2"]));
    assert_eq!(anytls["client-fingerprint"], "edge");
    assert_eq!(anytls["ech-opts"]["config"], "RUVGRjAwMTE=");

    // Mieru
    let mieru = by_name("JP-Mieru");
    assert_eq!(mieru["type"], "mieru");
    assert_eq!(mieru["transport"], "UDP");
    assert_eq!(mieru["port-range"], "2012-2020");

    // Pre-1.19.9 Mihomo/Verge filters out ECH-enabled nodes cleanly
    let (_, _, old_meta_body) =
        render_subscription(&user, full_protocol_nodes(), "clash-verge/v1.7.7").unwrap();
    let old_parsed: Value = serde_saphyr::from_str(&old_meta_body).unwrap();
    assert!(
        old_parsed["proxies"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["name"] != "SG-VLESS-WS")
    );
}

#[test]
fn test_03_sing_box_json_and_version_adaptation() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), "SFA/1.2 sing-box 1.13.0").unwrap();

    assert_eq!(content_type, "application/json");
    assert_userinfo_header(&headers);
    assert_eq!(
        headers.get("profile-title").map(String::as_str),
        Some("base64:WEJvYXJkUHJv")
    );

    let parsed: Value = serde_json::from_str(&body).expect("Sing-box JSON must parse cleanly");
    let outbounds = parsed["outbounds"].as_array().expect("outbounds array");
    let by_tag = |tag: &str| {
        outbounds
            .iter()
            .find(|o| o["tag"] == tag)
            .unwrap_or_else(|| panic!("missing outbound {tag}"))
    };

    // >= 1.13.0 upgrades `dns-out`/`block` outbounds to route rule actions
    assert!(outbounds.iter().all(|o| o["type"] != "dns" && o["type"] != "block"));
    assert_eq!(parsed["route"]["rules"][0]["action"], "hijack-dns");

    // VLESS Reality + uTLS + Multiplex
    let vless_reality = by_tag("HK-VLESS-Reality");
    assert_eq!(vless_reality["tls"]["reality"]["enabled"], true);
    assert_eq!(
        vless_reality["tls"]["reality"]["public_key"],
        "REALITY_PUB_KEY_12345"
    );
    assert_eq!(vless_reality["tls"]["utls"]["fingerprint"], "chrome");
    assert_eq!(vless_reality["multiplex"]["brutal"]["down_mbps"], 300);

    // Hysteria2 (`server_ports` uses colon `20000:30000` & `hop_interval` `"30s"`)
    let hy2 = by_tag("JP-Hysteria2");
    assert_eq!(hy2["type"], "hysteria2");
    assert_eq!(hy2["server_ports"], json!(["20000:30000"]));
    assert_eq!(hy2["hop_interval"], "30s");
    assert_eq!(hy2["obfs"]["type"], "salamander");
    assert_eq!(hy2["obfs"]["password"], "hy2_obfs_password_99");
    assert_eq!(hy2["tls"]["alpn"], json!(["h3"]));

    // TUIC v5 & AnyTLS
    let tuic = by_tag("UK-TUIC-v5");
    assert_eq!(tuic["congestion_control"], "bbr");
    assert_eq!(tuic["tls"]["alpn"], json!(["h3"]));

    let anytls = by_tag("US-AnyTLS");
    assert_eq!(anytls["tls"]["server_name"], "us-anytls-sni.xboard.test");
    assert_eq!(anytls["tls"]["utls"]["fingerprint"], "edge");
    assert_eq!(anytls["tls"]["ech"]["enabled"], true);

    // Legacy sing-box 1.9.0 downgrades tun `address` -> `inet4_address`/`inet6_address` & filters Reality (<1.6.0 kept for 1.9, <1.5 for Hy2)
    let (_, _, legacy_body) =
        render_subscription(&user, full_protocol_nodes(), "sing-box/1.5.0").unwrap();
    let legacy: Value = serde_json::from_str(&legacy_body).unwrap();
    assert!(legacy["inbounds"][0].get("inet4_address").is_some());
    assert!(
        legacy["outbounds"]
            .as_array()
            .unwrap()
            .iter()
            .all(|o| o["tag"] != "HK-VLESS-Reality")
    );
}

#[test]
fn test_04_surge_ini_conf_and_subfields() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), "Surge iOS/2600").unwrap();

    assert_eq!(content_type, "application/octet-stream");
    assert_userinfo_header(&headers);
    assert!(body.starts_with("#!MANAGED-CONFIG https://sub.xboard.test/s/"));
    assert!(body.contains("[General]"));
    assert!(body.contains("上传流量：5GB\\n下载流量：15GB\\n剩余流量：80GB\\n套餐流量：100GB"));
    assert!(body.contains("[Proxy]"));
    assert!(body.contains("[Proxy Group]"));
    assert!(body.contains("DOMAIN,sub.xboard.test,DIRECT"));

    assert!(body.contains(
        "HK-SS-Obfs = ss,hk-ss.xboard.test,8388,encrypt-method=aes-256-gcm,password=550e8400-e29b-41d4-a716-446655440000,tfo=true,udp-relay=true,obfs=tls,obfs-host=www.bing.com,obfs-uri=/ss"
    ));
    assert!(body.contains("SG-SS2022 = ss,sg-ss2022.xboard.test,9388,encrypt-method=2022-blake3-aes-256-gcm"));
    assert!(body.contains(
        "US-VMess-WS = vmess,us-vmess.xboard.test,443,username=550e8400-e29b-41d4-a716-446655440000,vmess-aead=true,tfo=true,udp-relay=true,tls=true,sni=us-vmess-sni.xboard.test,ws=true,ws-path=/vmess-ws,ws-headers=Host:us-cdn.xboard.test"
    ));
    assert!(body.contains(
        "JP-Hysteria2 = hysteria2,jp-hy2.xboard.test,443,password=550e8400-e29b-41d4-a716-446655440000,sni=jp-hy2-sni.xboard.test,udp-relay=true,upload-bandwidth=100,download-bandwidth=500,obfs=salamander,obfs-password=hy2_obfs_password_99,port-hopping=20000-30000"
    ));
    assert!(body.contains(
        "US-AnyTLS = anytls,us-anytls.xboard.test,443,password=550e8400-e29b-41d4-a716-446655440000,sni=us-anytls-sni.xboard.test"
    ));
}

#[test]
fn test_05_surfboard_ini_conf_and_subfields() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), "Surfboard/2.24.0").unwrap();

    assert_eq!(content_type, "text/plain");
    assert_userinfo_header(&headers);
    assert!(body.starts_with("#!MANAGED-CONFIG https://sub.xboard.test/s/"));
    assert!(body.contains("[Proxy]"));
    assert!(body.contains("HK-SS-Obfs=ss,hk-ss.xboard.test,8388"));
    assert!(body.contains("SG-SS2022=ss,sg-ss2022.xboard.test,9388"));
    assert!(body.contains("US-VMess-WS=vmess,us-vmess.xboard.test,443"));
    assert!(body.contains("TW-Trojan-WS=trojan,tw-trojan.xboard.test,443"));
    assert!(body.contains(
        "US-AnyTLS=anytls,us-anytls.xboard.test,443,password=550e8400-e29b-41d4-a716-446655440000,tfo=true,udp-relay=true,sni=us-anytls-sni.xboard.test"
    ));
}

#[test]
fn test_06_stash_yaml_and_subfields() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), "Stash/3.4.0").unwrap();

    assert_eq!(content_type, "text/yaml");
    assert_userinfo_header(&headers);

    let parsed: Value = serde_saphyr::from_str(&body).expect("Stash YAML must parse cleanly");
    let proxies = parsed["proxies"].as_array().expect("proxies array");
    let by_name = |name: &str| {
        proxies
            .iter()
            .find(|p| p["name"] == name)
            .unwrap_or_else(|| panic!("missing Stash proxy {name}"))
    };

    // Trojan Reality is globally excluded in Stash
    assert!(proxies.iter().all(|p| p["name"] != "KR-Trojan-Reality"));

    // VLESS Reality in Stash sets both `servername` and `sni`, plus `flow` & `client-fingerprint`
    let vless = by_name("HK-VLESS-Reality");
    assert_eq!(vless["servername"], "www.microsoft.com");
    assert_eq!(vless["sni"], "www.microsoft.com");
    assert_eq!(vless["flow"], "xtls-rprx-vision");
    assert_eq!(vless["client-fingerprint"], "chrome");

    // Stash Hysteria2 uses `up-speed`, `down-speed`, `auth`, `obfs`, `obfs-password`
    let hy2 = by_name("JP-Hysteria2");
    assert_eq!(hy2["type"], "hysteria2");
    assert_eq!(hy2["up-speed"], 100);
    assert_eq!(hy2["down-speed"], 500);
    assert_eq!(hy2["auth"], USER_UUID);
    assert_eq!(hy2["obfs"], "salamander");
    assert_eq!(hy2["obfs-password"], "hy2_obfs_password_99");

    // Stash TUIC
    let tuic = by_name("UK-TUIC-v5");
    assert_eq!(tuic["reduce-rtt"], true);
    assert_eq!(tuic["heartbeat-interval"], 10000);
}

#[test]
fn test_07_quantumult_x_base64_lines_and_subfields() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), "Quantumult%20X/1.5.2").unwrap();

    assert_eq!(content_type, "text/plain");
    assert_userinfo_header(&headers);

    let decoded = String::from_utf8(BASE64_STD.decode(body.trim()).expect("valid Base64")).unwrap();
    let lines: Vec<&str> = decoded.lines().collect();

    assert!(lines.iter().any(|l| l.contains("tag=剩余流量：80 GB")));
    assert!(lines.iter().any(|l| {
        l.starts_with("vless=hk-reality.xboard.test:443")
            && l.contains("reality-base64-pubkey=REALITY_PUB_KEY_12345")
            && l.contains("reality-hex-shortid=a1b2c3d4")
            && l.contains("obfs-host=www.microsoft.com")
            && l.contains("vless-flow=xtls-rprx-vision")
    }));
    assert!(lines.iter().any(|l| {
        l.starts_with("vless=sg-vless.xboard.test:8443")
            && l.contains("obfs=wss")
            && l.contains("obfs-uri=/vless-ws")
            && l.contains("tls-verification=true")
            && l.contains("obfs-host=cdn-sg.xboard.test")
    }));
    assert!(lines.iter().any(|l| {
        l.starts_with("anytls=us-anytls.xboard.test:443")
            && l.contains("over-tls=true")
            && l.contains("tls-verification=true")
            && l.contains("tls-host=us-anytls-sni.xboard.test")
    }));
    // HTTP line must NOT contain `udp-relay=true`
    let http_line = lines
        .iter()
        .find(|l| l.starts_with("http=hk-http.xboard.test:8080"))
        .expect("QX http line");
    assert!(!http_line.contains("udp-relay=true"));
}

#[test]
fn test_08_shadowrocket_base64_uris_and_status_line() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), "Shadowrocket/2650").unwrap();

    assert_eq!(content_type, "text/plain");
    assert_userinfo_header(&headers);

    let decoded = String::from_utf8(BASE64_STD.decode(body.trim()).expect("valid Base64")).unwrap();
    let lines: Vec<&str> = decoded.lines().collect();
    assert_eq!(
        lines[0],
        "STATUS=🚀↑:5GB,↓:15GB,TOT:100GB💡Expires:2027-01-01"
    );

    // Check VLESS Reality URI
    let vless_reality_line = lines
        .iter()
        .find(|l| l.starts_with("vless://") && l.contains("pbk=REALITY_PUB_KEY_12345"))
        .expect("Shadowrocket VLESS Reality line");
    assert!(vless_reality_line.contains("xtls=2"));
    assert!(vless_reality_line.contains("sni=www.microsoft.com"));
    assert!(vless_reality_line.contains("sid=a1b2c3d4"));
    assert!(vless_reality_line.contains("fp=chrome"));

    // Check Hysteria2 URI
    let hy2_line = lines
        .iter()
        .find(|l| l.starts_with("hysteria2://"))
        .expect("Shadowrocket Hysteria2 line");
    let hy2_url = Url::parse(hy2_line).expect("valid hysteria2 URL");
    let hy2_q: std::collections::HashMap<_, _> = hy2_url.query_pairs().into_owned().collect();
    assert_eq!(hy2_q.get("obfs").map(String::as_str), Some("salamander"));
    assert_eq!(
        hy2_q.get("obfs-password").map(String::as_str),
        Some("hy2_obfs_password_99")
    );
    assert_eq!(hy2_q.get("mport").map(String::as_str), Some("20000-30000"));
    assert_eq!(hy2_q.get("keepalive").map(String::as_str), Some("30"));
    assert_eq!(
        hy2_q.get("peer").map(String::as_str),
        Some("jp-hy2-sni.xboard.test")
    );
    assert_eq!(hy2_q.get("alpn").map(String::as_str), Some("h3"));

    // Check TUIC & AnyTLS URIs parse cleanly
    let tuic_line = lines
        .iter()
        .find(|l| l.starts_with("tuic://"))
        .expect("Shadowrocket TUIC line");
    let tuic_url = Url::parse(tuic_line).expect("valid tuic URL");
    let tuic_q: std::collections::HashMap<_, _> = tuic_url.query_pairs().into_owned().collect();
    assert_eq!(
        tuic_q.get("congestion_control").map(String::as_str),
        Some("bbr")
    );

    let anytls_line = lines
        .iter()
        .find(|l| l.starts_with("anytls://"))
        .expect("Shadowrocket AnyTLS line");
    let anytls_url = Url::parse(anytls_line).expect("valid anytls URL");
    let anytls_q: std::collections::HashMap<_, _> = anytls_url.query_pairs().into_owned().collect();
    assert_eq!(anytls_q.get("fp").map(String::as_str), Some("edge"));
    assert_eq!(anytls_q.get("alpn").map(String::as_str), Some("h2"));
}

#[test]
fn test_09_loon_lines_and_subfields() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), "Loon/680").unwrap();

    assert_eq!(content_type, "text/plain");
    assert_userinfo_header(&headers);

    let lines: Vec<&str> = body.lines().collect();
    // Trojan Reality filtered out in Loon (`999.9.9`)
    assert!(lines.iter().all(|l| !l.starts_with("KR-Trojan-Reality=")));

    assert!(lines.iter().any(|l| {
        l.starts_with("HK-VLESS-Reality=VLESS,hk-reality.xboard.test,443")
            && l.contains("flow=xtls-rprx-vision")
            && l.contains("public-key=REALITY_PUB_KEY_12345")
            && l.contains("short-id=a1b2c3d4")
            && l.contains("sni=www.microsoft.com")
    }));
    assert!(lines.iter().any(|l| {
        l.starts_with("JP-VLESS-gRPC=VLESS")
            && l.contains("transport=grpc")
            && l.contains("grpc-service-name=vlessGrpcSvc")
    }));
    assert!(lines.iter().any(|l| {
        l.starts_with("JP-Hysteria2=Hysteria2,jp-hy2.xboard.test,443")
            && l.contains("sni=jp-hy2-sni.xboard.test")
            && l.contains("salamander-password=hy2_obfs_password_99")
            && l.contains("download-bandwidth=500")
    }));
    assert!(lines.iter().any(|l| {
        l.starts_with("US-AnyTLS=anytls,us-anytls.xboard.test,443")
            && l.contains("sni=us-anytls-sni.xboard.test")
    }));
}

#[test]
fn test_10_shadowsocks_sip008_json() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), ClientProtocolFlag::Shadowsocks).unwrap();

    assert_eq!(content_type, "application/json");
    assert_userinfo_header(&headers);

    let parsed: Value = serde_json::from_str(&body).expect("SIP008 JSON must parse cleanly");
    assert_eq!(parsed["version"], 1);
    assert_eq!(parsed["bytes_used"], 20 * GIB);
    assert_eq!(parsed["bytes_remaining"], 80 * GIB);

    let servers = parsed["servers"].as_array().expect("servers array");
    // 3 virtual info nodes (cloned from classic SS `HK-SS-Obfs`) + 1 real `HK-SS-Obfs` = 4 servers; SS2022 excluded
    assert_eq!(servers.len(), 4);
    assert_eq!(servers[0]["remarks"], "剩余流量：80 GB");
    assert_eq!(servers[3]["remarks"], "HK-SS-Obfs");
    assert_eq!(servers[3]["method"], "aes-256-gcm");
    assert_eq!(servers[3]["server_port"], 8388);
}

#[test]
fn test_11_general_base64_uris_and_url_validity() {
    let user = sample_user();
    let (content_type, headers, body) =
        render_subscription(&user, full_protocol_nodes(), "v2rayN/6.45").unwrap();

    assert_eq!(content_type, "text/plain");
    assert_userinfo_header(&headers);

    let decoded = String::from_utf8(BASE64_STD.decode(body.trim()).expect("valid Base64")).unwrap();
    let lines: Vec<&str> = decoded.lines().collect();
    assert!(!lines.is_empty());

    for line in &lines {
        if let Some(vmess_b64) = line.strip_prefix("vmess://") {
            let vmess_bytes = BASE64_STD
                .decode(vmess_b64)
                .expect("vmess:// payload must be valid Base64");
            let vmess_json: Value =
                serde_json::from_slice(&vmess_bytes).expect("vmess:// payload must be valid JSON");
            assert_eq!(vmess_json["v"], "2");
            if vmess_json["ps"] == "US-VMess-WS" {
                assert_eq!(vmess_json["tls"], "tls");
                assert_eq!(vmess_json["sni"], "us-vmess-sni.xboard.test");
                assert_eq!(vmess_json["fp"], "safari");
                assert_eq!(vmess_json["alpn"], "h2,http/1.1");
                assert_eq!(vmess_json["path"], "/vmess-ws");
                assert_eq!(vmess_json["host"], "us-cdn.xboard.test");
            }
        } else {
            let parsed_url =
                Url::parse(line).unwrap_or_else(|e| panic!("invalid URI `{line}`: {e}"));
            if line.starts_with("ss://") && line.contains("sg-ss2022") {
                let decoded_user = BASE64_URL_NOPAD
                    .decode(parsed_url.username())
                    .expect("valid URL-safe Base64 SS userinfo");
                let creds = String::from_utf8(decoded_user).unwrap();
                assert!(creds.starts_with("2022-blake3-aes-256-gcm:"));
            }
        }
    }

    // Verify IPv6 bracketed host in VLESS gRPC URI
    assert!(
        lines
            .iter()
            .any(|l| l.contains("@[2001:db8::8888]:2053?") && l.contains("serviceName=vlessGrpcSvc"))
    );
}

#[test]
fn test_12_virtual_info_nodes_prefixes_filters_and_ua_matching() {
    // 1. User-Agent priority matching (`ClashMeta` before `Clash`)
    assert_eq!(
        resolve_client_info("Clash.Meta/v1.18.1".into()).protocol,
        ClientProtocolFlag::ClashMeta
    );
    assert_eq!(
        resolve_client_info("Mihomo/1.19.0".into()).protocol,
        ClientProtocolFlag::ClashMeta
    );
    assert_eq!(
        resolve_client_info("Clash/2023.08.17".into()).protocol,
        ClientProtocolFlag::Clash
    );
    assert_eq!(
        resolve_client_info("HiddifyNext/2.0.5".into()).protocol,
        ClientProtocolFlag::SingBox
    );
    assert_eq!(
        resolve_client_info("Mozilla/5.0 UnknownClient".into()).protocol,
        ClientProtocolFlag::General
    );

    // 2. `types_filter` + `keywords_filter` + `show_protocol_to_server` + `过滤掉N条线路`
    let mut user = sample_user();
    user.show_protocol_to_server = true;
    user.types_filter = Some("vless|hysteria".to_string());
    user.keywords_filter = Some("HK|JP".to_string());
    user.expired_at = None; // permanent (`长期有效`)

    let rendered =
        render_subscription_structured(&user, full_protocol_nodes(), ClientProtocolFlag::ClashMeta)
            .unwrap();
    let parsed: Value = serde_saphyr::from_str(&rendered.body).unwrap();
    let names: Vec<&str> = parsed["proxies"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();

    // 15 total nodes -> 3 matched (`HK-VLESS-Reality`, `JP-VLESS-gRPC`, `JP-Hysteria2`), 12 rejected
    assert_eq!(names[0], "[vless]剩余流量：80 GB");
    assert_eq!(names[1], "[vless]距离下次重置剩余：12 天");
    assert_eq!(names[2], "[vless]套餐到期：长期有效");
    assert_eq!(names[3], "[vless]过滤掉12条线路");
    assert_eq!(names[4], "[vless]HK-VLESS-Reality");
    assert_eq!(names[5], "[vless]JP-VLESS-gRPC");
    assert_eq!(names[6], "[Hy2]JP-Hysteria2");
}

#[test]
fn test_13_xray_v26_11_9_vless_xhttp_pqv_encryption_and_finalmask_alignment() {
    let mut user = sample_user();
    user.show_info_to_server = false;

    let v26_node = NodeConfig {
        id: 99,
        name: "US-VLESS-v26-XHTTP-PQ".to_string(),
        node_type: "vless".to_string(),
        host: "v26.xboard.test".to_string(),
        port: 443,
        ports: None,
        password: None,
        created_at: 1_700_000_000,
        tags: vec!["v26".to_string()],
        protocol_settings: json!({
            "tls": 2,
            "network": "xhttp",
            "flow": "xtls-rprx-vision-udp443",
            "encryption": {
                "enabled": true,
                "encryption": "mlkem768x25519plus.native.0rtt.100-111-1111.75-0-111.MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY",
                "decryption": "mlkem768x25519plus.native.600s.serverPrivKey"
            },
            "network_settings": {
                "path": "/xhttp-v26",
                "host": "cdn.v26.test",
                "mode": "packet-up",
                "extra": {
                    "noGRPCHeader": true,
                    "xPaddingBytes": "100-1000",
                    "scMaxEachPostBytes": 1000000,
                    "scMinPostsIntervalMs": "30-60",
                    "headers": {
                        "User-Agent": "Mozilla/5.0",
                        "Host": "should-be-stripped.example.com"
                    },
                    "xmux": {
                        "maxConnections": "1-4",
                        "maxConcurrency": "16-32",
                        "cMaxReuseTimes": 64,
                        "hMaxRequestTimes": "600-900",
                        "hMaxReusableSecs": "1800-3000",
                        "hKeepAlivePeriod": 30
                    },
                    "downloadSettings": {
                        "address": "dl.v26.test",
                        "port": 8443,
                        "network": "xhttp",
                        "security": "reality",
                        "realitySettings": {
                            "serverName": "dl-sni.v26.test",
                            "publicKey": "DL_REALITY_PUB_KEY",
                            "shortId": "11223344",
                            "fingerprint": "chrome",
                            "support_x25519mlkem768": true
                        },
                        "xhttpSettings": {
                            "path": "/xhttp-dl",
                            "host": "dl-cdn.v26.test",
                            "xmux": {
                                "maxConnections": "2",
                                "hKeepAlivePeriod": 45
                            }
                        }
                    }
                }
            },
            "reality_settings": {
                "server_name": "www.microsoft.com",
                "public_key": "REALITY_PUB_V26",
                "short_id": "a1b2c3d4",
                "spider_x": "/v26-spx",
                "mldsa65Verify": "MLDSA65_VERIFY_PUB_KEY",
                "allow_insecure": false
            },
            "utls": {
                "enabled": true,
                "fingerprint": "chrome"
            },
            "finalmask": {
                "tcp": [{
                    "type": "fragment",
                    "settings": { "packets": "tlshello" }
                }]
            }
        }),
    };

    // 1. General (Xray / v2rayN / V2Box share link): keeps `-udp443`, pqv, encryption, xhttp mode/extra, spx, fm
    let general_sub =
        render_subscription_structured(&user, vec![v26_node.clone()], ClientProtocolFlag::General)
            .unwrap();
    let gen_decoded =
        String::from_utf8(BASE64_STD.decode(general_sub.body.trim()).unwrap()).unwrap();
    let gen_line = gen_decoded.lines().next().unwrap();
    let parsed_url = Url::parse(gen_line).expect("valid vless share URI");
    let qmap: std::collections::HashMap<_, _> = parsed_url.query_pairs().into_owned().collect();
    assert_eq!(qmap.get("type").map(String::as_str), Some("xhttp"));
    assert_eq!(qmap.get("mode").map(String::as_str), Some("packet-up"));
    assert_eq!(qmap.get("security").map(String::as_str), Some("reality"));
    assert_eq!(
        qmap.get("encryption").map(String::as_str),
        Some("mlkem768x25519plus.native.0rtt.100-111-1111.75-0-111.MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY")
    );
    assert_eq!(
        qmap.get("flow").map(String::as_str),
        Some("xtls-rprx-vision-udp443")
    );
    assert_eq!(
        qmap.get("pqv").map(String::as_str),
        Some("MLDSA65_VERIFY_PUB_KEY")
    );
    assert_eq!(qmap.get("spx").map(String::as_str), Some("/v26-spx"));
    assert_eq!(qmap.get("host").map(String::as_str), Some("cdn.v26.test"));
    assert_eq!(qmap.get("path").map(String::as_str), Some("/xhttp-v26"));
    let extra_val: Value = serde_json::from_str(qmap.get("extra").unwrap()).unwrap();
    assert_eq!(extra_val["noGRPCHeader"], true);
    let fm_val: Value = serde_json::from_str(qmap.get("fm").unwrap()).unwrap();
    assert_eq!(fm_val["tcp"][0]["type"], "fragment");

    // 2. ClashMeta / Mihomo:
    //    - flow normalized to `xtls-rprx-vision`
    //    - `mldsa65Verify` does NOT silently flip `support-x25519mlkem768`
    //    - `xmux` -> `reuse-settings` inner kebab-case keys
    //    - `downloadSettings` -> `download-settings` inner Mihomo keys (`server`, `servername`, `reality-opts`, `reuse-settings`)
    let cm = render_subscription_structured(&user, vec![v26_node.clone()], ClientProtocolFlag::ClashMeta)
        .unwrap();
    let cm_yaml: Value = serde_saphyr::from_str(&cm.body).expect("valid Mihomo YAML");
    let proxy = &cm_yaml["proxies"][0];
    assert_eq!(proxy["flow"], "xtls-rprx-vision");
    assert_eq!(
        proxy["encryption"],
        "mlkem768x25519plus.native.0rtt.100-111-1111.75-0-111.MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY"
    );
    assert_eq!(proxy["network"], "xhttp");
    assert_eq!(proxy["xhttp-opts"]["path"], "/xhttp-v26");
    assert_eq!(proxy["xhttp-opts"]["host"], "cdn.v26.test");
    assert_eq!(proxy["xhttp-opts"]["mode"], "packet-up");
    assert_eq!(proxy["xhttp-opts"]["no-grpc-header"], true);
    assert_eq!(proxy["xhttp-opts"]["x-padding-bytes"], "100-1000");
    assert_eq!(proxy["xhttp-opts"]["sc-max-each-post-bytes"], "1000000");
    assert_eq!(proxy["xhttp-opts"]["sc-min-posts-interval-ms"], "30-60");
    assert_eq!(proxy["xhttp-opts"]["headers"]["User-Agent"], "Mozilla/5.0");
    assert!(proxy["xhttp-opts"]["headers"].get("Host").is_none());
    assert_eq!(proxy["xhttp-opts"]["reuse-settings"]["max-connections"], "1-4");
    assert_eq!(proxy["xhttp-opts"]["reuse-settings"]["max-concurrency"], "16-32");
    assert_eq!(proxy["xhttp-opts"]["reuse-settings"]["c-max-reuse-times"], "64");
    assert_eq!(proxy["xhttp-opts"]["reuse-settings"]["h-max-request-times"], "600-900");
    assert_eq!(proxy["xhttp-opts"]["reuse-settings"]["h-max-reusable-secs"], "1800-3000");
    assert_eq!(proxy["xhttp-opts"]["reuse-settings"]["h-keep-alive-period"], 30);
    assert_eq!(proxy["xhttp-opts"]["download-settings"]["server"], "dl.v26.test");
    assert_eq!(proxy["xhttp-opts"]["download-settings"]["port"], 8443);
    assert_eq!(proxy["xhttp-opts"]["download-settings"]["path"], "/xhttp-dl");
    assert_eq!(proxy["xhttp-opts"]["download-settings"]["host"], "dl-cdn.v26.test");
    assert_eq!(proxy["xhttp-opts"]["download-settings"]["tls"], true);
    assert_eq!(proxy["xhttp-opts"]["download-settings"]["servername"], "dl-sni.v26.test");
    assert_eq!(proxy["xhttp-opts"]["download-settings"]["client-fingerprint"], "chrome");
    assert_eq!(
        proxy["xhttp-opts"]["download-settings"]["reality-opts"]["public-key"],
        "DL_REALITY_PUB_KEY"
    );
    assert_eq!(
        proxy["xhttp-opts"]["download-settings"]["reality-opts"]["short-id"],
        "11223344"
    );
    assert_eq!(
        proxy["xhttp-opts"]["download-settings"]["reality-opts"]["support-x25519mlkem768"],
        true
    );
    assert_eq!(
        proxy["xhttp-opts"]["download-settings"]["reuse-settings"]["max-connections"],
        "2"
    );
    assert_eq!(
        proxy["xhttp-opts"]["download-settings"]["reuse-settings"]["h-keep-alive-period"],
        45
    );
    // Crucial: `mldsa65Verify` alone MUST NOT turn on `support-x25519mlkem768`
    assert!(proxy["reality-opts"].get("support-x25519mlkem768").is_none());

    // Explicit `support_x25519mlkem768: true` enables `support-x25519mlkem768` in Mihomo & Stash
    let mut pq_kex_node = v26_node.clone();
    pq_kex_node.protocol_settings["reality_settings"]["support_x25519mlkem768"] = json!(true);
    let cm_pq = render_subscription_structured(&user, vec![pq_kex_node.clone()], ClientProtocolFlag::ClashMeta)
        .unwrap();
    let cm_pq_yaml: Value = serde_saphyr::from_str(&cm_pq.body).unwrap();
    assert_eq!(
        cm_pq_yaml["proxies"][0]["reality-opts"]["support-x25519mlkem768"],
        true
    );

    // 3. Shadowrocket: encryption, pqv, obfs=xhttp, mode, extra, fm, xtls=2
    let sr = render_subscription_structured(
        &user,
        vec![v26_node.clone()],
        ClientProtocolFlag::Shadowrocket,
    )
    .unwrap();
    let sr_decoded = String::from_utf8(BASE64_STD.decode(sr.body.trim()).unwrap()).unwrap();
    let sr_vless = sr_decoded
        .lines()
        .find(|l| l.starts_with("vless://"))
        .expect("shadowrocket vless line");
    let sr_url = Url::parse(sr_vless).expect("valid shadowrocket URI");
    let sr_q: std::collections::HashMap<_, _> = sr_url.query_pairs().into_owned().collect();
    assert_eq!(sr_q.get("xtls").map(String::as_str), Some("2"));
    assert_eq!(
        sr_q.get("encryption").map(String::as_str),
        Some("mlkem768x25519plus.native.0rtt.100-111-1111.75-0-111.MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY")
    );
    assert_eq!(
        sr_q.get("pqv").map(String::as_str),
        Some("MLDSA65_VERIFY_PUB_KEY")
    );
    assert_eq!(sr_q.get("obfs").map(String::as_str), Some("xhttp"));
    assert_eq!(sr_q.get("mode").map(String::as_str), Some("packet-up"));
    assert!(sr_q.contains_key("extra"));
    assert!(sr_q.contains_key("fm"));

    // Shadowrocket Trojan XHTTP MUST NOT be dropped by subscription filter
    let trojan_xhttp = NodeConfig {
        id: 100,
        name: "HK-Trojan-XHTTP".to_string(),
        node_type: "trojan".to_string(),
        host: "tr-xhttp.xboard.test".to_string(),
        port: 443,
        ports: None,
        password: None,
        created_at: 1_700_000_000,
        tags: vec![],
        protocol_settings: json!({
            "tls": 1,
            "network": "xhttp",
            "tls_settings": { "server_name": "tr-xhttp.xboard.test", "allow_insecure": false },
            "network_settings": { "path": "/tr-xhttp", "host": "tr-cdn.xboard.test", "mode": "stream-up" }
        }),
    };
    let sr_tr = render_subscription_structured(
        &user,
        vec![trojan_xhttp],
        ClientProtocolFlag::Shadowrocket,
    )
    .unwrap();
    let sr_tr_decoded = String::from_utf8(BASE64_STD.decode(sr_tr.body.trim()).unwrap()).unwrap();
    assert!(
        sr_tr_decoded.contains("trojan://") && sr_tr_decoded.contains("obfs=xhttp"),
        "Shadowrocket must retain and render Trojan XHTTP node"
    );

    // 4. Stash: normalized flow, complete xhttp-opts + reuse-settings + download-settings (`sni` key)
    let stash = render_subscription_structured(&user, vec![pq_kex_node], ClientProtocolFlag::Stash)
        .unwrap();
    let stash_yaml: Value = serde_saphyr::from_str(&stash.body).expect("valid Stash YAML");
    let sp = &stash_yaml["proxies"][0];
    assert_eq!(sp["flow"], "xtls-rprx-vision");
    assert_eq!(sp["network"], "xhttp");
    assert_eq!(sp["xhttp-opts"]["mode"], "packet-up");
    assert_eq!(sp["xhttp-opts"]["no-grpc-header"], true);
    assert_eq!(sp["xhttp-opts"]["sc-max-each-post-bytes"], "1000000");
    assert_eq!(sp["xhttp-opts"]["reuse-settings"]["max-connections"], "1-4");
    assert_eq!(sp["xhttp-opts"]["download-settings"]["server"], "dl.v26.test");
    assert_eq!(sp["xhttp-opts"]["download-settings"]["sni"], "dl-sni.v26.test");
    assert_eq!(sp["reality-opts"]["support-x25519mlkem768"], true);
    assert_eq!(
        sp["encryption"],
        "mlkem768x25519plus.native.0rtt.100-111-1111.75-0-111.MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY"
    );

    // 5. Loon: `xhttp-mode=` (NOT `mode=`), VLESS Encryption discrete fields, XMUX + downlink, preserves `-udp443`
    let loon =
        render_subscription_structured(&user, vec![v26_node], ClientProtocolFlag::Loon).unwrap();
    assert!(loon.body.contains("transport=xhttp"));
    assert!(loon.body.contains("xhttp-mode=packet-up"));
    assert!(!loon.body.contains(",mode=packet-up"));
    assert!(loon.body.contains("flow=xtls-rprx-vision-udp443"));
    assert!(loon.body.contains("encryption-mode=native"));
    assert!(loon.body.contains("encryption-rtt=0rtt"));
    assert!(
        loon.body
            .contains("encryption-public-keys=\"MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY\"")
    );
    assert!(loon.body.contains("encryption-padding=100-111-1111.75-0-111"));
    assert!(loon.body.contains("xhttp-no-grpc-header=true"));
    assert!(loon.body.contains("xhttp-padding-bytes=100-1000"));
    assert!(loon.body.contains("xhttp-max-post-bytes=1000000"));
    assert!(loon.body.contains("xhttp-xmux-max-connections=1-4"));
    assert!(loon.body.contains("xhttp-download-server=dl.v26.test"));
    assert!(loon.body.contains("xhttp-download-port=8443"));
    assert!(loon.body.contains("xhttp-download-public-key=\"DL_REALITY_PUB_KEY\""));

    // 6. Sing-box & Quantumult X normalize `xtls-rprx-vision-udp443` -> `xtls-rprx-vision` (TCP Reality)
    let tcp_udp443_node = NodeConfig {
        id: 101,
        name: "US-VLESS-TCP-UDP443".to_string(),
        node_type: "vless".to_string(),
        host: "tcp443.xboard.test".to_string(),
        port: 443,
        ports: None,
        password: None,
        created_at: 1_700_000_000,
        tags: vec![],
        protocol_settings: json!({
            "tls": 2,
            "network": "tcp",
            "flow": "xtls-rprx-vision-udp443",
            "reality_settings": {
                "server_name": "www.microsoft.com",
                "public_key": "REALITY_PUB_TCP",
                "short_id": "abcd"
            }
        }),
    };
    let sb = render_subscription_structured(
        &user,
        vec![tcp_udp443_node.clone()],
        ClientProtocolFlag::SingBox,
    )
    .unwrap();
    let sb_json: Value = serde_json::from_str(&sb.body).unwrap();
    let sb_node = sb_json["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["tag"] == "US-VLESS-TCP-UDP443")
        .expect("sing-box TCP VLESS node");
    assert_eq!(sb_node["flow"], "xtls-rprx-vision");

    let qx = render_subscription_structured(
        &user,
        vec![tcp_udp443_node],
        ClientProtocolFlag::QuantumultX,
    )
    .unwrap();
    let qx_decoded = String::from_utf8(BASE64_STD.decode(qx.body.trim()).unwrap()).unwrap();
    assert!(qx_decoded.contains("vless-flow=xtls-rprx-vision,"));
    assert!(!qx_decoded.contains("xtls-rprx-vision-udp443"));
}

#[test]
fn test_14_v2bx_e2e_regressions_default_tcp_reality_utls_and_anytls_alpn() {
    let user = sample_user();
    let nodes = vec![
        // 1. Default-TCP Trojan (omitted `network`) must not be filtered out of Clash Meta
        NodeConfig {
            id: 201,
            name: "Default-TCP-Trojan".to_string(),
            node_type: "trojan".to_string(),
            host: "tr.e2e.test".to_string(),
            port: 443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec![],
            protocol_settings: json!({
                "tls": 1,
                "tls_settings": { "server_name": "tr.e2e.test", "allow_insecure": true }
            }),
        },
        // 2. REALITY node without explicit `utls` block must still emit default uTLS fingerprint `"chrome"`
        NodeConfig {
            id: 202,
            name: "Reality-No-UTLS".to_string(),
            node_type: "vless".to_string(),
            host: "rl.e2e.test".to_string(),
            port: 443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec![],
            protocol_settings: json!({
                "tls": 2,
                "reality_settings": {
                    "server_name": "www.microsoft.com",
                    "public_key": "PUB_KEY_E2E",
                    "short_id": "a1b2"
                }
            }),
        },
        // 3. AnyTLS without explicit ALPN must NOT default to QUIC `["h3"]` in Sing-Box
        NodeConfig {
            id: 203,
            name: "AnyTLS-No-ALPN".to_string(),
            node_type: "anytls".to_string(),
            host: "any.e2e.test".to_string(),
            port: 443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec![],
            protocol_settings: json!({
                "tls": { "server_name": "any.e2e.test", "allow_insecure": true }
            }),
        },
        // 4. Trojan REALITY without explicit `utls` block must also emit default `fp=chrome`
        NodeConfig {
            id: 204,
            name: "Trojan-Reality-No-UTLS".to_string(),
            node_type: "trojan".to_string(),
            host: "tr-rl.e2e.test".to_string(),
            port: 443,
            ports: None,
            password: None,
            created_at: 1_700_000_000,
            tags: vec![],
            protocol_settings: json!({
                "tls": 2,
                "reality_settings": {
                    "server_name": "www.microsoft.com",
                    "public_key": "TR_PUB_KEY_E2E",
                    "short_id": "c3d4"
                }
            }),
        },
    ];

    // Clash Meta keeps default-TCP Trojan + default-TCP VLESS Reality with `client-fingerprint: chrome`
    let cm = render_subscription_structured(&user, nodes.clone(), ClientProtocolFlag::ClashMeta)
        .unwrap();
    let cm_yaml: Value = serde_saphyr::from_str(&cm.body).expect("valid Mihomo YAML");
    let proxies = cm_yaml["proxies"].as_array().unwrap();
    assert!(proxies.iter().any(|p| p["name"] == "Default-TCP-Trojan"));
    let rl_cm = proxies
        .iter()
        .find(|p| p["name"] == "Reality-No-UTLS")
        .expect("Reality node in Mihomo");
    assert_eq!(rl_cm["client-fingerprint"], "chrome");

    // Sing-Box sets `tls.utls.fingerprint = chrome` on REALITY and omits `alpn` on AnyTLS
    let sb = render_subscription_structured(&user, nodes.clone(), ClientProtocolFlag::SingBox)
        .unwrap();
    let sb_json: Value = serde_json::from_str(&sb.body).unwrap();
    let outbounds = sb_json["outbounds"].as_array().unwrap();
    let rl_sb = outbounds
        .iter()
        .find(|o| o["tag"] == "Reality-No-UTLS")
        .expect("Reality node in Sing-Box");
    assert_eq!(rl_sb["tls"]["utls"]["enabled"], true);
    assert_eq!(rl_sb["tls"]["utls"]["fingerprint"], "chrome");
    let any_sb = outbounds
        .iter()
        .find(|o| o["tag"] == "AnyTLS-No-ALPN")
        .expect("AnyTLS node in Sing-Box");
    assert!(any_sb["tls"].get("alpn").is_none());

    // Stash sets `client-fingerprint: chrome` on REALITY
    let stash = render_subscription_structured(&user, nodes.clone(), ClientProtocolFlag::Stash)
        .unwrap();
    let stash_yaml: Value = serde_saphyr::from_str(&stash.body).expect("valid Stash YAML");
    let rl_stash = stash_yaml["proxies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Reality-No-UTLS")
        .expect("Reality node in Stash");
    assert_eq!(rl_stash["client-fingerprint"], "chrome");

    // General share URIs include `fp=chrome` on BOTH VLESS REALITY and Trojan REALITY
    let gen_sub = render_subscription_structured(&user, nodes, ClientProtocolFlag::General).unwrap();
    let gen_decoded = String::from_utf8(BASE64_STD.decode(gen_sub.body.trim()).unwrap()).unwrap();
    let rl_line = gen_decoded
        .lines()
        .find(|l| l.starts_with("vless://"))
        .expect("VLESS URI");
    let rl_url = Url::parse(rl_line).unwrap();
    let q: std::collections::HashMap<_, _> = rl_url.query_pairs().into_owned().collect();
    assert_eq!(q.get("fp").map(String::as_str), Some("chrome"));

    let tr_rl_line = gen_decoded
        .lines()
        .find(|l| l.starts_with("trojan://") && l.contains("security=reality"))
        .expect("Trojan REALITY URI");
    let tr_rl_url = Url::parse(tr_rl_line).unwrap();
    let tr_q: std::collections::HashMap<_, _> = tr_rl_url.query_pairs().into_owned().collect();
    assert_eq!(tr_q.get("fp").map(String::as_str), Some("chrome"));
}

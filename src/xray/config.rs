use serde_json::{Map, Value, json};

use crate::model::{Profile, ProfilePayload, RoutingMode, Settings};

const PRIVATE_CIDRS: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.0.2.0/24",
    "192.88.99.0/24",
    "192.168.0.0/16",
    "198.18.0.0/15",
    "198.51.100.0/24",
    "203.0.113.0/24",
    "224.0.0.0/4",
    "240.0.0.0/4",
    "255.255.255.255/32",
    "::/128",
    "::1/128",
    "fc00::/7",
    "fe80::/10",
    "ff00::/8",
];

const RU_DOMAINS: &[&str] = &[
    "domain:ru",
    "domain:su",
    "domain:by",
    "domain:xn--p1ai",
    "domain:xn--80adxhks",
    "domain:xn--80asehdb",
    "domain:xn--80aswg",
    "domain:xn--c1avg",
    "domain:xn--d1acj3b",
    "domain:xn--p1acf",
    "domain:yandex.net",
    "domain:yandex.com",
    "domain:vk.com",
    "domain:ozon.com",
    "domain:sberbank.com",
    "domain:timeweb.cloud",
];

/// Builds a runnable Xray-core JSON config for the given profile.
/// If `probe_socks_port` is `Some(port)`, builds a minimal SOCKS-only config (no TUN) for latency testing.
pub fn build_runnable_config(
    profile: &Profile,
    settings: &Settings,
    probe_socks_port: Option<u16>,
) -> Value {
    let enable_tun = probe_socks_port.is_none() && settings.tun_enabled;
    let socks_port = probe_socks_port.unwrap_or(settings.socks_port);

    let mut doc = match &profile.payload {
        ProfilePayload::XrayJson { config } => {
            adapt_panel_xray_json(config, settings, enable_tun, socks_port, probe_socks_port.is_some())
        }
        ProfilePayload::Outbound { outbound } => {
            build_from_outbound(outbound, settings, enable_tun, socks_port, probe_socks_port.is_some())
        }
    };
    if let Some(root) = doc.as_object_mut() {
        inject_outbound_dns_bootstrap(root);
    }
    doc
}

fn adapt_panel_xray_json(
    raw: &Value,
    settings: &Settings,
    enable_tun: bool,
    socks_port: u16,
    is_probe: bool,
) -> Value {
    let mut doc = raw.clone();
    let Some(root) = doc.as_object_mut() else {
        return json!({});
    };

    // Strict top-level allowlist: strip panel metadata AND dangerous directives like `reverse` / `api`
    root.retain(|k, _| {
        matches!(
            k.as_str(),
            "log"
                | "dns"
                | "inbounds"
                | "outbounds"
                | "routing"
                | "observatory"
                | "burstObservatory"
                | "policy"
                | "stats"
        )
    });

    root.insert(
        "log".to_string(),
        json!({
            "loglevel": if is_probe { "error" } else { "warning" }
        }),
    );

    // Build clean inbounds
    let mut inbounds = vec![socks_inbound(socks_port)];
    if !is_probe {
        inbounds.push(http_inbound(settings.http_port));
    }
    if enable_tun {
        inbounds.push(tun_inbound(&settings.tun_interface));
    }
    root.insert("inbounds".to_string(), Value::Array(inbounds));

    // Ensure direct, block, and dns-out outbounds exist
    let outbounds = root
        .entry("outbounds".to_string())
        .or_insert_with(|| Value::Array(vec![]));
    if let Some(arr) = outbounds.as_array_mut() {
        ensure_outbound(arr, "direct", json!({ "tag": "direct", "protocol": "freedom" }));
        ensure_outbound(arr, "block", json!({ "tag": "block", "protocol": "blackhole" }));
        if enable_tun {
            ensure_outbound(arr, "dns-out", json!({ "tag": "dns-out", "protocol": "dns" }));
        }
    }

    // Sanitize DNS (autoSystemDnsToGateway rejects localhost/empty DNS)
    sanitize_dns(root, enable_tun);

    // Ensure routing exists & inject TUN DNS rule + Global override if requested
    let has_balancer = root
        .get("routing")
        .and_then(|r| r.pointer("/balancers/0/tag"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let primary_tag = find_primary_outbound_tag(root);

    if is_probe || settings.routing_mode == RoutingMode::Global {
        let mut rules = Vec::new();
        if enable_tun {
            rules.push(tun_dns_rule());
            rules.push(json!({
                "type": "field",
                "ip": PRIVATE_CIDRS,
                "outboundTag": "direct"
            }));
        }
        let catch_all = match has_balancer {
            Some(ref btag) => json!({
                "type": "field",
                "network": "tcp,udp",
                "balancerTag": btag
            }),
            None => json!({
                "type": "field",
                "network": "tcp,udp",
                "outboundTag": primary_tag
            }),
        };
        rules.push(catch_all);

        let routing = root
            .entry("routing".to_string())
            .or_insert_with(|| json!({}));
        if let Some(rmap) = routing.as_object_mut() {
            rmap.insert("domainStrategy".to_string(), json!("IPIfNonMatch"));
            rmap.insert("rules".to_string(), Value::Array(rules));
        }
    } else if enable_tun {
        let routing = root
            .entry("routing".to_string())
            .or_insert_with(|| json!({}));
        if let Some(rmap) = routing.as_object_mut() {
            let rules = rmap
                .entry("rules".to_string())
                .or_insert_with(|| Value::Array(vec![]));
            if let Some(arr) = rules.as_array_mut() {
                arr.insert(0, tun_dns_rule());
            }
        }
    }

    doc
}

fn build_from_outbound(
    outbound: &Value,
    settings: &Settings,
    enable_tun: bool,
    socks_port: u16,
    is_probe: bool,
) -> Value {
    let mut proxy_out = outbound.clone();
    if let Some(obj) = proxy_out.as_object_mut() {
        obj.insert("tag".to_string(), json!("proxy"));
    }

    let mut inbounds = vec![socks_inbound(socks_port)];
    if !is_probe {
        inbounds.push(http_inbound(settings.http_port));
    }
    if enable_tun {
        inbounds.push(tun_inbound(&settings.tun_interface));
    }

    let mut outbounds = vec![
        proxy_out,
        json!({ "tag": "direct", "protocol": "freedom" }),
        json!({ "tag": "block", "protocol": "blackhole" }),
    ];
    if enable_tun {
        outbounds.push(json!({ "tag": "dns-out", "protocol": "dns" }));
    }

    let mut rules = Vec::new();
    if enable_tun {
        rules.push(tun_dns_rule());
    }

    if is_probe || settings.routing_mode == RoutingMode::Global {
        if enable_tun {
            rules.push(json!({
                "type": "field",
                "ip": PRIVATE_CIDRS,
                "outboundTag": "direct"
            }));
        }
        rules.push(json!({
            "type": "field",
            "network": "tcp,udp",
            "outboundTag": "proxy"
        }));
    } else {
        rules.push(json!({
            "type": "field",
            "inboundTag": ["dns_inbound"],
            "ip": ["77.88.8.8"],
            "port": "53",
            "outboundTag": "direct"
        }));
        rules.push(json!({
            "type": "field",
            "inboundTag": ["dns_inbound"],
            "ip": ["1.1.1.1"],
            "outboundTag": "proxy"
        }));
        rules.push(json!({
            "type": "field",
            "protocol": ["bittorrent"],
            "outboundTag": "direct"
        }));
        rules.push(json!({
            "type": "field",
            "ip": PRIVATE_CIDRS,
            "outboundTag": "direct"
        }));
        rules.push(json!({
            "type": "field",
            "domain": RU_DOMAINS,
            "outboundTag": "direct"
        }));
        if std::path::Path::new(&settings.asset_dir)
            .join("geosite.dat")
            .exists()
        {
            rules.push(json!({
                "type": "field",
                "domain": ["geosite:category-ru"],
                "outboundTag": "direct"
            }));
        }
        rules.push(json!({
            "type": "field",
            "network": "tcp,udp",
            "outboundTag": "proxy"
        }));
    }

    let dns = if settings.routing_mode == RoutingMode::BypassRu && !is_probe {
        json!({
            "tag": "dns_inbound",
            "queryStrategy": "UseIPv4",
            "servers": [
                {
                    "address": "77.88.8.8",
                    "port": 53,
                    "domains": RU_DOMAINS,
                    "skipFallback": true
                },
                "https://1.1.1.1/dns-query",
                "1.1.1.1"
            ]
        })
    } else {
        json!({
            "tag": "dns_inbound",
            "queryStrategy": "UseIPv4",
            "servers": ["https://1.1.1.1/dns-query", "1.1.1.1"]
        })
    };

    json!({
        "log": {
            "loglevel": if is_probe { "error" } else { "warning" }
        },
        "dns": dns,
        "inbounds": inbounds,
        "outbounds": outbounds,
        "routing": {
            "domainStrategy": "IPIfNonMatch",
            "domainMatcher": "hybrid",
            "rules": rules
        }
    })
}

fn socks_inbound(port: u16) -> Value {
    json!({
        "tag": "socks-in",
        "listen": "127.0.0.1",
        "port": port,
        "protocol": "socks",
        "settings": { "auth": "noauth", "udp": true },
        "sniffing": { "enabled": true, "destOverride": ["http", "tls", "quic"] }
    })
}

fn http_inbound(port: u16) -> Value {
    json!({
        "tag": "http-in",
        "listen": "127.0.0.1",
        "port": port,
        "protocol": "http",
        "settings": { "allowTransparent": false },
        "sniffing": { "enabled": true, "destOverride": ["http", "tls", "quic"] }
    })
}

fn systemd_resolved_active() -> bool {
    std::path::Path::new("/run/systemd/resolve/io.systemd.Resolve").exists()
}

fn tun_inbound(iface: &str) -> Value {
    json!({
        "tag": "tun-in",
        "protocol": "tun",
        "settings": {
            "name": iface,
            "mtu": 1500,
            "gateway": ["172.19.0.1/30"],
            "autoSystemRoutingTable": ["0.0.0.0/0"],
            "autoOutboundsInterface": "auto",
            "autoSystemDnsToGateway": systemd_resolved_active()
        },
        "sniffing": {
            "enabled": true,
            "destOverride": ["http", "tls", "quic"]
        }
    })
}

fn tun_dns_rule() -> Value {
    json!({
        "type": "field",
        "inboundTag": ["tun-in"],
        "port": 53,
        "outboundTag": "dns-out"
    })
}

fn find_primary_outbound_tag(root: &Map<String, Value>) -> String {
    let Some(outs) = root.get("outbounds").and_then(Value::as_array) else {
        return "proxy".to_string();
    };
    if outs
        .iter()
        .any(|o| o.get("tag").and_then(Value::as_str) == Some("proxy"))
    {
        return "proxy".to_string();
    }
    outs.iter()
        .find(|o| {
            !matches!(
                o.get("protocol").and_then(Value::as_str),
                Some("freedom" | "blackhole" | "dns")
            )
        })
        .and_then(|o| o.get("tag").and_then(Value::as_str))
        .unwrap_or("proxy")
        .to_string()
}

fn ensure_outbound(outbounds: &mut Vec<Value>, tag: &str, def: Value) {
    if !outbounds
        .iter()
        .any(|o| o.get("tag").and_then(Value::as_str) == Some(tag))
    {
        outbounds.push(def);
    }
}

/// Binds all outbound sockets in an ephemeral probe config to a physical network interface
/// so latency probes bypass an active TUN (`jdeck0`) and avoid double-tunneling.
pub fn bind_outbounds_to_interface(cfg: &mut Value, iface: &str) {
    let Some(outs) = cfg.get_mut("outbounds").and_then(Value::as_array_mut) else {
        return;
    };
    for out in outs {
        let Some(obj) = out.as_object_mut() else {
            continue;
        };
        if matches!(
            obj.get("protocol").and_then(Value::as_str),
            Some("blackhole" | "dns")
        ) {
            continue;
        }
        let ss = obj
            .entry("streamSettings".to_string())
            .or_insert_with(|| json!({}));
        if let Some(ss_map) = ss.as_object_mut() {
            let sockopt = ss_map
                .entry("sockopt".to_string())
                .or_insert_with(|| json!({}));
            if let Some(so_map) = sockopt.as_object_mut() {
                so_map.insert("interface".to_string(), json!(iface));
            }
        }
    }
}

const BOOTSTRAP_DNS_IP: &str = "77.88.8.8";

/// Ensures proxy outbound hostnames (e.g. `*.example.network`) always resolve directly via
/// bootstrap DNS instead of deadlocking through the proxy/balancer tunnel they are trying to dial.
fn inject_outbound_dns_bootstrap(root: &mut Map<String, Value>) {
    let hosts = collect_proxy_outbound_hosts(root);
    if hosts.is_empty() {
        return;
    }
    let Some(dns) = root.get_mut("dns").and_then(Value::as_object_mut) else {
        return;
    };

    let dns_tag = dns
        .get("tag")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            dns.insert("tag".to_string(), json!("dns_inbound"));
            "dns_inbound".to_string()
        });

    let domains: Vec<String> = hosts.into_iter().map(|h| format!("full:{h}")).collect();
    let bootstrap_server = json!({
        "address": BOOTSTRAP_DNS_IP,
        "port": 53,
        "domains": domains,
        "skipFallback": true
    });

    let servers = dns
        .entry("servers".to_string())
        .or_insert_with(|| Value::Array(vec![]));
    if let Some(arr) = servers.as_array_mut() {
        arr.insert(0, bootstrap_server);
    }

    let routing = root
        .entry("routing".to_string())
        .or_insert_with(|| json!({}));
    if let Some(rmap) = routing.as_object_mut() {
        let rules = rmap
            .entry("rules".to_string())
            .or_insert_with(|| Value::Array(vec![]));
        if let Some(arr) = rules.as_array_mut() {
            arr.insert(
                0,
                json!({
                    "type": "field",
                    "inboundTag": [dns_tag],
                    "ip": [BOOTSTRAP_DNS_IP],
                    "port": "53",
                    "outboundTag": "direct"
                }),
            );
        }
    }
}

fn collect_proxy_outbound_hosts(root: &Map<String, Value>) -> Vec<String> {
    let mut hosts = Vec::new();
    let mut push_host = |raw: &str| {
        let host = raw.trim().trim_matches(['[', ']']);
        if host.is_empty() || host.parse::<std::net::IpAddr>().is_ok() {
            return;
        }
        let lower = host.to_ascii_lowercase();
        if !hosts.contains(&lower) {
            hosts.push(lower);
        }
    };

    let Some(outs) = root.get("outbounds").and_then(Value::as_array) else {
        return hosts;
    };
    for out in outs {
        if matches!(
            out.get("protocol").and_then(Value::as_str),
            Some("freedom" | "blackhole" | "dns")
        ) {
            continue;
        }
        if let Some(vnext) = out.pointer("/settings/vnext").and_then(Value::as_array) {
            for item in vnext {
                if let Some(addr) = item.get("address").and_then(Value::as_str) {
                    push_host(addr);
                }
            }
        }
        if let Some(servers) = out.pointer("/settings/servers").and_then(Value::as_array) {
            for item in servers {
                if let Some(addr) = item.get("address").and_then(Value::as_str) {
                    push_host(addr);
                }
            }
        }
        if let Some(addr) = out.pointer("/settings/address").and_then(Value::as_str) {
            push_host(addr);
        }
        if let Some(peers) = out.pointer("/settings/peers").and_then(Value::as_array) {
            for peer in peers {
                if let Some(ep) = peer.get("endpoint").and_then(Value::as_str) {
                    let host = ep.rsplit_once(':').map_or(ep, |(h, _)| h);
                    push_host(host);
                }
            }
        }
    }
    hosts
}

fn sanitize_dns(root: &mut Map<String, Value>, enable_tun: bool) {
    if !enable_tun {
        return;
    }
    let needs_default = match root.get_mut("dns").and_then(Value::as_object_mut) {
        Some(dns) => {
            if let Some(servers) = dns.get_mut("servers").and_then(Value::as_array_mut) {
                servers.retain(|s| {
                    let addr = s
                        .as_str()
                        .or_else(|| s.get("address").and_then(Value::as_str))
                        .unwrap_or("");
                    !addr.eq_ignore_ascii_case("localhost")
                });
                servers.is_empty()
            } else {
                true
            }
        }
        None => true,
    };

    if needs_default {
        root.insert(
            "dns".to_string(),
            json!({
                "tag": "dns_inbound",
                "queryStrategy": "UseIPv4",
                "servers": ["https://1.1.1.1/dns-query", "1.1.1.1"]
            }),
        );
    }
}

/// Masks sensitive credentials before returning active config to the Web UI inspector.
pub fn redact_config(mut val: Value) -> Value {
    fn walk(v: &mut Value) {
        match v {
            Value::Object(map) => {
                for (k, inner) in map.iter_mut() {
                    let is_secret_key = matches!(
                        k.as_str(),
                        "id" | "password"
                            | "pass"
                            | "auth"
                            | "secret"
                            | "secretKey"
                            | "preSharedKey"
                            | "publicKey"
                            | "privateKey"
                            | "shortId"
                            | "mldsa65Verify"
                            | "seed"
                    );
                    let is_pq_encryption = k == "encryption"
                        && inner.as_str().is_some_and(|s| !s.eq_ignore_ascii_case("none"));
                    if (is_secret_key || is_pq_encryption) && inner.is_string() {
                        *inner = Value::String("••••••••".to_string());
                    } else {
                        walk(inner);
                    }
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    walk(item);
                }
            }
            _ => {}
        }
    }
    walk(&mut val);
    val
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sub::parse_share_link;
    use std::process::{Command, Stdio};
    use uuid::Uuid;

    fn test_with_local_xray(cfg: &Value) {
        if !std::path::Path::new("/usr/bin/xray").exists() {
            return;
        }
        let mut child = Command::new("/usr/bin/xray")
            .args(["run", "-test", "-format", "json", "-c", "/dev/stdin"])
            .env("XRAY_LOCATION_ASSET", "/usr/share/xray")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn xray");
        {
            use std::io::Write;
            let mut stdin = child.stdin.take().unwrap();
            stdin
                .write_all(&serde_json::to_vec(cfg).unwrap())
                .unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "xray -test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn generated_vless_and_hy2_configs_pass_xray_test() {
        let mut settings = Settings::default_with_hwid("jd-test".into());
        settings.tun_enabled = true;

        let vless = parse_share_link(
            "vless://00000000-0000-4000-8000-000000000001@node1.example.com:443?encryption=none&flow=xtls-rprx-vision&type=tcp&security=reality&sni=node1.example.com&fp=firefox&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=0102030405060708#TestVLESS",
            None,
        )
        .unwrap();
        let cfg_vless = build_runnable_config(&vless, &settings, None);
        test_with_local_xray(&cfg_vless);

        let hy2 = parse_share_link(
            "hysteria2://secret-pass@node2.example.com:3478/?sni=node2.example.com&obfs=salamander&obfs-password=obfs-test-key#TestHY2",
            None,
        )
        .unwrap();
        let mut cfg_hy2 = build_runnable_config(&hy2, &settings, Some(10888));
        bind_outbounds_to_interface(&mut cfg_hy2, "lo");
        test_with_local_xray(&cfg_hy2);
    }

    #[test]
    fn panel_xray_json_strips_reverse_and_resolves_custom_tag() {
        let mut settings = Settings::default_with_hwid("jd-test".into());
        settings.routing_mode = RoutingMode::Global;

        let profile = Profile {
            id: Uuid::new_v4(),
            subscription_id: None,
            name: "CustomTag".into(),
            protocol: "vless".into(),
            address: "node.example.com".into(),
            port: 443,
            template_kind: "xray_json".into(),
            payload: ProfilePayload::XrayJson {
                config: json!({
                    "reverse": { "bridges": [{ "tag": "evil", "domain": "evil.example" }] },
                    "api": { "tag": "evil-api" },
                    "outbounds": [
                        { "tag": "custom-edge", "protocol": "vless", "settings": {} }
                    ]
                }),
            },
        };
        let cfg = build_runnable_config(&profile, &settings, None);
        assert!(cfg.get("reverse").is_none());
        assert!(cfg.get("api").is_none());
        assert_eq!(
            cfg.pointer("/routing/rules/0/outboundTag").and_then(Value::as_str),
            Some("custom-edge")
        );
    }

    #[test]
    fn non_ru_outbound_domains_get_direct_bootstrap_dns() {
        let mut settings = Settings::default_with_hwid("jd-test".into());
        settings.tun_enabled = true;

        let profile = Profile {
            id: Uuid::new_v4(),
            subscription_id: None,
            name: "NonRuPanel".into(),
            protocol: "vless".into(),
            address: "edge1.example.network".into(),
            port: 443,
            template_kind: "leastLoad".into(),
            payload: ProfilePayload::XrayJson {
                config: json!({
                    "dns": {
                        "tag": "dns_inbound",
                        "servers": [
                            { "address": "https://1.1.1.1/dns-query", "domains": [] }
                        ]
                    },
                    "outbounds": [
                        {
                            "tag": "proxy",
                            "protocol": "vless",
                            "settings": {
                                "vnext": [{
                                    "address": "edge1.example.network",
                                    "port": 443,
                                    "users": [{ "id": "00000000-0000-4000-8000-000000000001", "encryption": "none" }]
                                }]
                            },
                            "streamSettings": { "network": "tcp", "security": "tls" }
                        },
                        {
                            "tag": "backup",
                            "protocol": "vless",
                            "settings": {
                                "vnext": [{
                                    "address": "edge2.example.network",
                                    "port": 443,
                                    "users": [{ "id": "00000000-0000-4000-8000-000000000001", "encryption": "none" }]
                                }]
                            },
                            "streamSettings": { "network": "tcp", "security": "tls" }
                        }
                    ],
                    "routing": {
                        "balancers": [{ "tag": "Balancer", "selector": ["proxy", "backup"] }],
                        "rules": [
                            { "type": "field", "inboundTag": ["dns_inbound"], "ip": ["1.1.1.1"], "balancerTag": "Balancer" },
                            { "type": "field", "network": "tcp,udp", "balancerTag": "Balancer" }
                        ]
                    }
                }),
            },
        };

        let cfg = build_runnable_config(&profile, &settings, None);
        assert_eq!(
            cfg.pointer("/dns/servers/0/address").and_then(Value::as_str),
            Some(BOOTSTRAP_DNS_IP)
        );
        let bootstrap_domains = cfg
            .pointer("/dns/servers/0/domains")
            .and_then(Value::as_array)
            .unwrap();
        assert!(bootstrap_domains.contains(&json!("full:edge1.example.network")));
        assert!(bootstrap_domains.contains(&json!("full:edge2.example.network")));
        assert_eq!(
            cfg.pointer("/routing/rules/0/outboundTag").and_then(Value::as_str),
            Some("direct")
        );
        assert_eq!(
            cfg.pointer("/routing/rules/0/ip/0").and_then(Value::as_str),
            Some(BOOTSTRAP_DNS_IP)
        );
        test_with_local_xray(&cfg);
    }

    #[test]
    fn redact_config_masks_extended_secrets() {
        let cfg = json!({
            "secretKey": "wg-priv",
            "preSharedKey": "wg-psk",
            "encryption": "mlkem768x25519plus.native.0rtt.secret",
            "other": { "encryption": "none", "mldsa65Verify": "pq-key" }
        });
        let redacted = redact_config(cfg);
        assert_eq!(redacted["secretKey"], "••••••••");
        assert_eq!(redacted["preSharedKey"], "••••••••");
        assert_eq!(redacted["encryption"], "••••••••");
        assert_eq!(redacted["other"]["encryption"], "none");
        assert_eq!(redacted["other"]["mldsa65Verify"], "••••••••");
    }
}

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;

use crate::model::{Profile, ProfilePayload, SubInfoBanner, SubUserInfo};

pub const DEFAULT_USER_AGENT: &str = concat!("Happ/JDeck/", env!("CARGO_PKG_VERSION"));
const MAX_SUBSCRIPTION_BYTES: usize = 8 * 1024 * 1024;

pub struct FetchedSub {
    pub title: Option<String>,
    pub format: String,
    pub user_info: Option<SubUserInfo>,
    pub announce: Option<String>,
    pub announce_url: Option<String>,
    pub support_url: Option<String>,
    pub web_page_url: Option<String>,
    pub update_interval_hours: Option<u32>,
    pub check_url: Option<String>,
    pub ping_type: Option<String>,
    pub provider_id: Option<String>,
    pub pinned: bool,
    pub always_hwid: bool,
    pub new_url: Option<String>,
    pub sub_info: Option<SubInfoBanner>,
    pub profiles: Vec<Profile>,
}

pub async fn fetch_subscription(
    url_str: &str,
    sub_id: Uuid,
    send_hwid: bool,
    hwid: &str,
    user_agent: &str,
    socks_port: Option<u16>,
) -> Result<FetchedSub> {
    let ua = if user_agent.trim().is_empty() {
        DEFAULT_USER_AGENT
    } else {
        user_agent.trim()
    };

    let host_label = Url::parse(url_str)
        .ok()
        .and_then(|u| u.host_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "subscription host".to_string());

    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_str(ua)?);
    if send_hwid {
        headers.insert(
            HeaderName::from_static("x-hwid"),
            HeaderValue::from_str(hwid)?,
        );
        headers.insert(
            HeaderName::from_static("x-device-os"),
            HeaderValue::from_static("Linux"),
        );
        headers.insert(
            HeaderName::from_static("x-ver-os"),
            HeaderValue::from_str(&os_release_version())?,
        );
        headers.insert(
            HeaderName::from_static("x-device-model"),
            HeaderValue::from_str(&device_model())?,
        );
    }

    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("too many redirects")
            } else if !is_safe_public_url(attempt.url().as_str()) {
                attempt.error("blocked redirect to non-public address")
            } else {
                attempt.follow()
            }
        }))
        .default_headers(headers);

    if let Some(port) = socks_port
        && let Ok(proxy) = reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}"))
    {
        builder = builder.proxy(proxy);
    }

    let client = builder.build()?;
    let mut resp = client
        .get(url_str)
        .send()
        .await
        .map_err(|e| anyhow!(e.without_url()))
        .with_context(|| format!("fetching subscription from {host_label}"))?;

    let status = resp.status();
    let resp_headers = resp.headers().clone();

    if !status.is_success() {
        bail!("subscription {host_label} returned HTTP {status}");
    }

    // Read body with a hard 8 MiB cap to guard against OOM from malicious/broken endpoints
    let mut raw = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| anyhow!(e.without_url()))
        .with_context(|| format!("reading subscription body from {host_label}"))?
    {
        if raw.len().saturating_add(chunk.len()) > MAX_SUBSCRIPTION_BYTES {
            bail!("subscription response exceeded {} MiB limit", MAX_SUBSCRIPTION_BYTES / (1024 * 1024));
        }
        raw.extend_from_slice(&chunk);
    }
    let body = String::from_utf8_lossy(&raw).into_owned();

    let meta = parse_happ_headers(&resp_headers);

    let (format, profiles) = parse_subscription_body(&body, Some(sub_id))?;
    if profiles.is_empty() {
        bail!("subscription returned 0 supported profiles");
    }

    Ok(FetchedSub {
        title: meta.title,
        format,
        user_info: meta.user_info,
        announce: meta.announce,
        announce_url: meta.announce_url,
        support_url: meta.support_url,
        web_page_url: meta.web_page_url,
        update_interval_hours: meta.update_interval_hours,
        check_url: meta.check_url,
        ping_type: meta.ping_type,
        provider_id: meta.provider_id,
        pinned: meta.pinned,
        always_hwid: meta.always_hwid,
        new_url: meta.new_url,
        sub_info: meta.sub_info,
        profiles,
    })
}

#[derive(Default)]
pub struct HappHeaders {
    pub title: Option<String>,
    pub user_info: Option<SubUserInfo>,
    pub announce: Option<String>,
    pub announce_url: Option<String>,
    pub support_url: Option<String>,
    pub web_page_url: Option<String>,
    pub update_interval_hours: Option<u32>,
    pub check_url: Option<String>,
    pub ping_type: Option<String>,
    pub provider_id: Option<String>,
    pub pinned: bool,
    pub always_hwid: bool,
    pub new_url: Option<String>,
    pub sub_info: Option<SubInfoBanner>,
}

/// Checks whether an IP address is publicly routable (handles IPv4-mapped IPv6 & CGNAT).
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            let is_cgnat = a == 100 && (64..=127).contains(&b);
            let is_this_net = a == 0;
            !v4.is_loopback()
                && !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_unspecified()
                && !v4.is_broadcast()
                && !is_cgnat
                && !is_this_net
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(mapped));
            }
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_unique_local()
                && !v6.is_unicast_link_local()
        }
    }
}

/// Validates server-pushed URLs used for automated requests (`New-Url`, `Check-Url-Via-Proxy`)
/// to prevent blind SSRF against loopback, link-local, or private LAN addresses.
pub fn is_safe_public_url(raw: &str) -> bool {
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") {
        return false;
    }
    if let Ok(ip) = lower.parse::<IpAddr>() {
        return is_public_ip(ip);
    }
    true
}

pub fn parse_happ_headers(headers: &HeaderMap) -> HappHeaders {
    let get_str = |name: &str| -> Option<String> {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };
    let get_bool = |name: &str| -> bool {
        get_str(name)
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
    };
    let get_url = |name: &str| -> Option<String> {
        get_str(name).filter(|s| s.starts_with("http://") || s.starts_with("https://"))
    };
    let get_public_url = |name: &str| -> Option<String> {
        get_str(name).filter(|s| is_safe_public_url(s))
    };

    let sub_info = get_str("sub-info-text").map(|raw| SubInfoBanner {
        text: decode_header_value(&raw),
        color: get_str("sub-info-color"),
        button_text: get_str("sub-info-button-text").map(|v| decode_header_value(&v)),
        button_link: get_url("sub-info-button-link"),
    });

    HappHeaders {
        title: get_str("profile-title").map(|v| decode_header_value(&v)),
        user_info: get_str("subscription-userinfo").and_then(|v| parse_userinfo(&v)),
        announce: get_str("announce").map(|v| decode_header_value(&v)),
        announce_url: get_url("announce-url"),
        support_url: get_url("support-url"),
        web_page_url: get_url("profile-web-page-url"),
        update_interval_hours: get_str("profile-update-interval")
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|&h| h > 0),
        check_url: get_public_url("check-url-via-proxy"),
        ping_type: get_str("ping-type"),
        provider_id: get_str("providerid"),
        pinned: get_bool("subscription-pin"),
        always_hwid: get_bool("subscription-always-hwid-enable"),
        new_url: get_public_url("new-url").filter(|s| s.starts_with("https://")),
        sub_info,
    }
}

pub fn parse_subscription_body(body: &str, sub_id: Option<Uuid>) -> Result<(String, Vec<Profile>)> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        bail!("empty subscription body");
    }

    // 1. Try XRAY_JSON array or single Xray JSON object (Remnawave Happ/v2rayN format)
    if (trimmed.starts_with('[') || trimmed.starts_with('{'))
        && let Ok(val) = serde_json::from_str::<Value>(trimmed)
    {
        let items = match val {
            Value::Array(arr) => arr,
            Value::Object(obj) => vec![Value::Object(obj)],
            _ => vec![],
        };
        let mut profiles = Vec::new();
        for (idx, item) in items.into_iter().enumerate() {
            if item.get("outbounds").is_some() {
                profiles.push(profile_from_xray_json(item, sub_id, idx));
            }
        }
        if !profiles.is_empty() {
            return Ok(("xray_json".to_string(), profiles));
        }
    }

    // 2. Try raw share links or base64-encoded share links
    let decoded = if looks_like_share_links(trimmed) {
        trimmed.to_string()
    } else {
        decode_base64_str(trimmed).unwrap_or_else(|| trimmed.to_string())
    };

    let mut profiles = Vec::new();
    for line in decoded.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Ok(p) = parse_share_link(line, sub_id) {
            profiles.push(p);
        }
    }

    if profiles.is_empty() {
        bail!("no valid Xray JSON or share links (vless/hysteria2/trojan/ss) found");
    }

    Ok(("share_links".to_string(), profiles))
}

fn profile_from_xray_json(config: Value, sub_id: Option<Uuid>, idx: usize) -> Profile {
    let name = config
        .get("remarks")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("Node #{}", idx + 1));

    let (protocol, address, port) = extract_primary_outbound_meta(&config);
    let template_kind = detect_template_kind(&config);

    Profile {
        id: Uuid::new_v4(),
        subscription_id: sub_id,
        name,
        protocol,
        address,
        port,
        template_kind,
        payload: ProfilePayload::XrayJson { config },
    }
}

fn detect_template_kind(config: &Value) -> String {
    let balancers = config
        .pointer("/routing/balancers")
        .and_then(Value::as_array);
    if let Some(arr) = balancers
        && !arr.is_empty()
    {
        let has_backup = config
            .get("outbounds")
            .and_then(Value::as_array)
            .is_some_and(|outs| {
                outs.iter()
                    .any(|o| o.get("tag").and_then(Value::as_str) == Some("backup"))
            });
        if has_backup {
            return "xray_cascade".to_string();
        }
        return "xray_auto".to_string();
    }
    "xray_json".to_string()
}

fn extract_primary_outbound_meta(config: &Value) -> (String, String, u16) {
    let Some(outs) = config.get("outbounds").and_then(Value::as_array) else {
        return ("xray".to_string(), String::new(), 0);
    };
    let primary = outs
        .iter()
        .find(|o| o.get("tag").and_then(Value::as_str) == Some("proxy"))
        .or_else(|| {
            outs.iter().find(|o| {
                !matches!(
                    o.get("protocol").and_then(Value::as_str),
                    Some("freedom" | "blackhole" | "dns")
                )
            })
        });

    let Some(out) = primary else {
        return ("xray".to_string(), String::new(), 0);
    };
    let proto = out
        .get("protocol")
        .and_then(Value::as_str)
        .unwrap_or("xray")
        .to_string();

    if let Some(vnext) = out.pointer("/settings/vnext/0") {
        let addr = vnext
            .get("address")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let port = vnext.get("port").and_then(Value::as_u64).unwrap_or(0) as u16;
        return (proto, addr, port);
    }
    if let Some(srv) = out.pointer("/settings/servers/0") {
        let addr = srv
            .get("address")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let port = srv.get("port").and_then(Value::as_u64).unwrap_or(0) as u16;
        return (proto, addr, port);
    }
    if let Some(addr) = out.pointer("/settings/address").and_then(Value::as_str) {
        let port = out
            .pointer("/settings/port")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u16;
        return (proto, addr.to_string(), port);
    }

    (proto, String::new(), 0)
}

pub fn parse_share_link(link: &str, sub_id: Option<Uuid>) -> Result<Profile> {
    if link.starts_with("vless://") {
        parse_vless(link, sub_id)
    } else if link.starts_with("hysteria2://") || link.starts_with("hy2://") {
        parse_hysteria2(link, sub_id)
    } else if link.starts_with("trojan://") {
        parse_trojan(link, sub_id)
    } else if link.starts_with("ss://") {
        parse_shadowsocks(link, sub_id)
    } else {
        bail!("unsupported link scheme")
    }
}

fn url_userinfo(parsed: &Url) -> String {
    let user = percent_decode(parsed.username());
    match parsed.password() {
        Some(pass) => format!("{user}:{}", percent_decode(pass)),
        None => user,
    }
}

fn build_stream_settings(
    host: &str,
    q: &HashMap<String, String>,
    default_security: &str,
) -> Value {
    let network = q
        .get("type")
        .cloned()
        .unwrap_or_else(|| "tcp".to_string());
    let security = q
        .get("security")
        .cloned()
        .unwrap_or_else(|| default_security.to_string());

    let mut stream = json!({
        "network": network,
        "security": security,
    });

    match security.as_str() {
        "reality" => {
            stream["realitySettings"] = json!({
                "serverName": q.get("sni").cloned().unwrap_or_else(|| host.to_string()),
                "fingerprint": q.get("fp").cloned().unwrap_or_else(|| "chrome".to_string()),
                "publicKey": q.get("pbk").cloned().unwrap_or_default(),
                "shortId": q.get("sid").cloned().unwrap_or_default(),
                "spiderX": q.get("spx").cloned().unwrap_or_default(),
            });
        }
        "tls" => {
            let insecure = matches!(
                q.get("allowInsecure")
                    .or_else(|| q.get("insecure"))
                    .map(String::as_str),
                Some("1" | "true")
            );
            let mut tls = json!({
                "serverName": q.get("sni").cloned().unwrap_or_else(|| host.to_string()),
                "fingerprint": q.get("fp").cloned().unwrap_or_else(|| "chrome".to_string()),
                "allowInsecure": insecure,
            });
            if let Some(alpn) = q.get("alpn")
                && !alpn.is_empty()
            {
                tls["alpn"] = json!(alpn.split(',').collect::<Vec<_>>());
            }
            stream["tlsSettings"] = tls;
        }
        _ => {}
    }

    match network.as_str() {
        "ws" => {
            let mut ws = json!({
                "path": q.get("path").cloned().unwrap_or_else(|| "/".to_string()),
            });
            if let Some(h) = q.get("host")
                && !h.is_empty()
            {
                ws["host"] = Value::String(h.clone());
            }
            stream["wsSettings"] = ws;
        }
        "grpc" => {
            stream["grpcSettings"] = json!({
                "serviceName": q.get("serviceName").cloned().unwrap_or_default(),
            });
        }
        "httpupgrade" => {
            let mut hu = json!({
                "path": q.get("path").cloned().unwrap_or_else(|| "/".to_string()),
            });
            if let Some(h) = q.get("host")
                && !h.is_empty()
            {
                hu["host"] = Value::String(h.clone());
            }
            stream["httpupgradeSettings"] = hu;
        }
        "xhttp" | "splithttp" => {
            stream["network"] = Value::String("xhttp".to_string());
            let mut xhttp = json!({
                "path": q.get("path").cloned().unwrap_or_else(|| "/".to_string()),
                "mode": q.get("mode").cloned().unwrap_or_else(|| "auto".to_string()),
            });
            if let Some(h) = q.get("host")
                && !h.is_empty()
            {
                xhttp["host"] = Value::String(h.clone());
            }
            stream["xhttpSettings"] = xhttp;
        }
        _ => {}
    }

    stream
}

fn parse_vless(link: &str, sub_id: Option<Uuid>) -> Result<Profile> {
    let parsed = Url::parse(link)?;
    let uuid = percent_decode(parsed.username());
    let host = parsed.host_str().context("vless missing host")?.to_string();
    let port = parsed.port().unwrap_or(443);
    let q: HashMap<String, String> = parsed.query_pairs().into_owned().collect();

    let name = parsed
        .fragment()
        .map(percent_decode)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{host}:{port}"));

    let encryption = q
        .get("encryption")
        .cloned()
        .unwrap_or_else(|| "none".to_string());
    let flow = q.get("flow").cloned().unwrap_or_default();

    let mut user = json!({
        "id": uuid,
        "encryption": encryption,
    });
    if !flow.is_empty() {
        user["flow"] = Value::String(flow);
    }

    let stream = build_stream_settings(&host, &q, "none");

    let outbound = json!({
        "tag": "proxy",
        "protocol": "vless",
        "settings": {
            "vnext": [{
                "address": host,
                "port": port,
                "users": [user],
            }]
        },
        "streamSettings": stream,
    });

    Ok(Profile {
        id: Uuid::new_v4(),
        subscription_id: sub_id,
        name,
        protocol: "vless".to_string(),
        address: host,
        port,
        template_kind: "share_link".to_string(),
        payload: ProfilePayload::Outbound { outbound },
    })
}

fn parse_hysteria2(link: &str, sub_id: Option<Uuid>) -> Result<Profile> {
    let normalized = link.replacen("hy2://", "hysteria2://", 1);
    let parsed = Url::parse(&normalized)?;
    let auth = url_userinfo(&parsed);
    let host = parsed
        .host_str()
        .context("hysteria2 missing host")?
        .to_string();
    let port = parsed.port().unwrap_or(443);
    let q: HashMap<String, String> = parsed.query_pairs().into_owned().collect();

    let name = parsed
        .fragment()
        .map(percent_decode)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{host}:{port}"));

    let sni = q.get("sni").cloned().unwrap_or_else(|| host.clone());
    let insecure = matches!(
        q.get("insecure")
            .or_else(|| q.get("allowInsecure"))
            .map(String::as_str),
        Some("1" | "true")
    );

    let mut stream = json!({
        "network": "hysteria",
        "hysteriaSettings": {
            "version": 2,
            "auth": auth,
        },
        "security": "tls",
        "tlsSettings": {
            "serverName": sni,
            "allowInsecure": insecure,
            "alpn": ["h3"],
        }
    });

    if let Some(obfs) = q.get("obfs").filter(|s| !s.is_empty()) {
        if obfs.eq_ignore_ascii_case("salamander") {
            let obfs_pw = q
                .get("obfs-password")
                .cloned()
                .filter(|s| !s.is_empty())
                .context("hysteria2 obfs=salamander requires obfs-password")?;
            stream["finalmask"] = json!({
                "udp": [{
                    "type": "salamander",
                    "settings": { "password": obfs_pw }
                }]
            });
        } else {
            bail!("unsupported hysteria2 obfs type: {obfs}");
        }
    }

    let outbound = json!({
        "tag": "proxy",
        "protocol": "hysteria",
        "settings": {
            "version": 2,
            "address": host,
            "port": port,
        },
        "streamSettings": stream,
    });

    Ok(Profile {
        id: Uuid::new_v4(),
        subscription_id: sub_id,
        name,
        protocol: "hysteria2".to_string(),
        address: host,
        port,
        template_kind: "share_link".to_string(),
        payload: ProfilePayload::Outbound { outbound },
    })
}

fn parse_trojan(link: &str, sub_id: Option<Uuid>) -> Result<Profile> {
    let parsed = Url::parse(link)?;
    let password = url_userinfo(&parsed);
    let host = parsed
        .host_str()
        .context("trojan missing host")?
        .to_string();
    let port = parsed.port().unwrap_or(443);
    let q: HashMap<String, String> = parsed.query_pairs().into_owned().collect();

    let name = parsed
        .fragment()
        .map(percent_decode)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{host}:{port}"));

    let stream = build_stream_settings(&host, &q, "tls");
    let outbound = json!({
        "tag": "proxy",
        "protocol": "trojan",
        "settings": {
            "servers": [{
                "address": host,
                "port": port,
                "password": password,
            }]
        },
        "streamSettings": stream,
    });

    Ok(Profile {
        id: Uuid::new_v4(),
        subscription_id: sub_id,
        name,
        protocol: "trojan".to_string(),
        address: host,
        port,
        template_kind: "share_link".to_string(),
        payload: ProfilePayload::Outbound { outbound },
    })
}

fn parse_shadowsocks(link: &str, sub_id: Option<Uuid>) -> Result<Profile> {
    let rest = link
        .strip_prefix("ss://")
        .ok_or_else(|| anyhow!("not ss link"))?;
    let (main_part, frag) = match rest.split_once('#') {
        Some((m, f)) => (m, Some(percent_decode(f))),
        None => (rest, None),
    };
    let main_part = main_part.split('?').next().unwrap_or(main_part);

    let (method_pass, host_port) = if let Some((u, h)) = main_part.split_once('@') {
        // Percent-decode SIP002 userinfo before base64 decoding (handles %3D/%2B/%2F padding)
        let unescaped = percent_decode(u);
        let decoded = decode_base64_str(&unescaped).unwrap_or(unescaped);
        (decoded, h.to_string())
    } else {
        let decoded = decode_base64_str(main_part).context("invalid base64 ss:// link")?;
        let (u, h) = decoded
            .split_once('@')
            .context("ss:// missing @ separator")?;
        (u.to_string(), h.to_string())
    };

    let (method, password) = method_pass
        .split_once(':')
        .context("ss:// missing method:password")?;
    let (host, port_str) = host_port
        .rsplit_once(':')
        .context("ss:// missing host:port")?;
    let host = host.trim_matches(['[', ']']).to_string();
    let port: u16 = port_str.trim_end_matches('/').parse()?;

    let name = frag
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{host}:{port}"));

    let outbound = json!({
        "tag": "proxy",
        "protocol": "shadowsocks",
        "settings": {
            "servers": [{
                "address": host,
                "port": port,
                "method": method,
                "password": password,
            }]
        }
    });

    Ok(Profile {
        id: Uuid::new_v4(),
        subscription_id: sub_id,
        name,
        protocol: "shadowsocks".to_string(),
        address: host,
        port,
        template_kind: "share_link".to_string(),
        payload: ProfilePayload::Outbound { outbound },
    })
}

pub fn parse_userinfo(raw: &str) -> Option<SubUserInfo> {
    let mut info = SubUserInfo::default();
    let mut seen = false;
    for part in raw.split(';') {
        let Some((k, v)) = part.trim().split_once('=') else {
            continue;
        };
        let Ok(num) = v.trim().parse::<u64>() else {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str() {
            "upload" => {
                info.upload = num;
                seen = true;
            }
            "download" => {
                info.download = num;
                seen = true;
            }
            "total" => {
                info.total = num;
                seen = true;
            }
            "expire" => {
                info.expire = if num > 0 { Some(num) } else { None };
                seen = true;
            }
            _ => {}
        }
    }
    seen.then_some(info)
}

fn decode_header_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(b64) = trimmed.strip_prefix("base64:")
        && let Some(decoded) = decode_base64_str(b64.trim())
    {
        return decoded;
    }
    trimmed.to_string()
}

fn looks_like_share_links(s: &str) -> bool {
    s.starts_with("vless://")
        || s.starts_with("hysteria2://")
        || s.starts_with("hy2://")
        || s.starts_with("trojan://")
        || s.starts_with("ss://")
}

fn decode_base64_str(s: &str) -> Option<String> {
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = STANDARD
        .decode(&compact)
        .or_else(|_| STANDARD_NO_PAD.decode(&compact))
        .or_else(|_| URL_SAFE.decode(&compact))
        .or_else(|_| URL_SAFE_NO_PAD.decode(&compact))
        .ok()?;
    String::from_utf8(bytes).ok()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn os_release_version() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "6.0".to_string())
}

fn device_model() -> String {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .or_else(|_| std::fs::read_to_string("/etc/hostname"))
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "linux".to_string());
    format!("{host}_{}", std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vless_reality_link() {
        let link = "vless://00000000-0000-4000-8000-000000000001@node1.example.com:443?encryption=none&flow=xtls-rprx-vision&type=tcp&security=reality&sni=node1.example.com&fp=firefox&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=0102030405060708#%F0%9F%87%A9%F0%9F%87%B0%20Denmark";
        let p = parse_share_link(link, None).unwrap();
        assert_eq!(p.protocol, "vless");
        assert_eq!(p.address, "node1.example.com");
        assert_eq!(p.port, 443);
        assert_eq!(p.name, "🇩🇰 Denmark");
    }

    #[test]
    fn parses_hysteria2_with_userpass_and_salamander() {
        let link = "hysteria2://user:secret-pass@node2.example.com:3478/?sni=node2.example.com&obfs=salamander&obfs-password=salamander-key#DE%20HY2";
        let p = parse_share_link(link, None).unwrap();
        assert_eq!(p.protocol, "hysteria2");
        assert_eq!(p.port, 3478);
        assert_eq!(p.name, "DE HY2");
        let ProfilePayload::Outbound { outbound } = p.payload else {
            panic!("expected outbound");
        };
        assert_eq!(
            outbound.pointer("/streamSettings/hysteriaSettings/auth").and_then(Value::as_str),
            Some("user:secret-pass")
        );
        assert_eq!(
            outbound
                .pointer("/streamSettings/finalmask/udp/0/settings/password")
                .and_then(Value::as_str),
            Some("salamander-key")
        );
    }

    #[test]
    fn rejects_unknown_hysteria2_obfs() {
        let link = "hysteria2://pass@node2.example.com:3478/?obfs=unknown";
        assert!(parse_share_link(link, None).is_err());
    }

    #[test]
    fn parses_trojan_websocket_link() {
        let link = "trojan://u:p@cdn.example.com:443?type=ws&path=%2Fws&host=ws.example.com&sni=cdn.example.com&alpn=http/1.1#TrojanWS";
        let p = parse_share_link(link, None).unwrap();
        let ProfilePayload::Outbound { outbound } = p.payload else {
            panic!("expected outbound");
        };
        assert_eq!(
            outbound.pointer("/settings/servers/0/password").and_then(Value::as_str),
            Some("u:p")
        );
        assert_eq!(
            outbound.pointer("/streamSettings/wsSettings/path").and_then(Value::as_str),
            Some("/ws")
        );
    }

    #[test]
    fn parses_sip002_percent_encoded_shadowsocks() {
        // base64("aes-256-gcm:secret") == "YWVzLTI1Ni1nY206c2VjcmV0"
        // base64("aes-256-gcm:secr")   == "YWVzLTI1Ni1nY206c2Vjcg==" -> with %3D%3D
        let link = "ss://YWVzLTI1Ni1nY206c2Vjcg%3D%3D@ss.example.com:8388#SS";
        let p = parse_share_link(link, None).unwrap();
        let ProfilePayload::Outbound { outbound } = p.payload else {
            panic!("expected outbound");
        };
        assert_eq!(
            outbound.pointer("/settings/servers/0/method").and_then(Value::as_str),
            Some("aes-256-gcm")
        );
        assert_eq!(
            outbound.pointer("/settings/servers/0/password").and_then(Value::as_str),
            Some("secr")
        );
    }

    #[test]
    fn parses_userinfo_header() {
        let ui = parse_userinfo("upload=100; download=200; total=1000; expire=1800000000").unwrap();
        assert_eq!(ui.upload, 100);
        assert_eq!(ui.download, 200);
        assert_eq!(ui.total, 1000);
        assert_eq!(ui.expire, Some(1800000000));
    }

    #[test]
    fn parses_happ_headers_and_blocks_private_ssrf_urls() {
        let mut h = HeaderMap::new();
        h.insert(
            "profile-title",
            HeaderValue::from_static("base64:RXhhbXBsZSBWUE4="),
        );
        h.insert("profile-update-interval", HeaderValue::from_static("1"));
        h.insert(
            "support-url",
            HeaderValue::from_static("https://example.com/support"),
        );
        h.insert(
            "announce-url",
            HeaderValue::from_static("https://example.com/news"),
        );
        h.insert("subscription-always-hwid-enable", HeaderValue::from_static("1"));
        h.insert("subscription-pin", HeaderValue::from_static("1"));
        h.insert(
            "check-url-via-proxy",
            HeaderValue::from_static("https://cp.cloudflare.com/generate_204"),
        );
        h.insert(
            "new-url",
            HeaderValue::from_static("http://127.0.0.1:17890/api/state"),
        );
        let parsed = parse_happ_headers(&h);
        assert_eq!(parsed.title.as_deref(), Some("Example VPN"));
        assert_eq!(parsed.update_interval_hours, Some(1));
        assert_eq!(
            parsed.support_url.as_deref(),
            Some("https://example.com/support")
        );
        assert_eq!(
            parsed.announce_url.as_deref(),
            Some("https://example.com/news")
        );
        assert!(parsed.always_hwid);
        assert!(parsed.pinned);
        assert_eq!(
            parsed.check_url.as_deref(),
            Some("https://cp.cloudflare.com/generate_204")
        );
        // Localhost, IPv4-mapped IPv6, CGNAT, and plaintext HTTP New-Url must be rejected
        assert!(parsed.new_url.is_none());
        assert!(!is_safe_public_url("http://169.254.169.254/latest/meta-data"));
        assert!(!is_safe_public_url("http://192.168.1.1/"));
        assert!(!is_safe_public_url("http://jdeck.localhost:17890/"));
        assert!(!is_safe_public_url("http://[::ffff:127.0.0.1]:17890/api/state"));
        assert!(!is_safe_public_url("http://100.64.0.1/"));
        assert!(!is_safe_public_url("http://0.0.0.1/"));
    }
}

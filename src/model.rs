use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RoutingMode {
    BypassRu,
    Global,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub routing_mode: RoutingMode,
    pub tun_enabled: bool,
    pub tun_interface: String,
    pub socks_port: u16,
    pub http_port: u16,
    pub auto_connect: bool,
    pub hwid: String,
    pub xray_path: String,
    pub asset_dir: String,
}

/// Public settings view exposed to Web UI / REST API (omits `hwid`).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SettingsView {
    pub routing_mode: RoutingMode,
    pub tun_enabled: bool,
    pub tun_interface: String,
    pub socks_port: u16,
    pub http_port: u16,
    pub auto_connect: bool,
    pub xray_path: String,
    pub asset_dir: String,
}

impl From<&Settings> for SettingsView {
    fn from(s: &Settings) -> Self {
        Self {
            routing_mode: s.routing_mode,
            tun_enabled: s.tun_enabled,
            tun_interface: s.tun_interface.clone(),
            socks_port: s.socks_port,
            http_port: s.http_port,
            auto_connect: s.auto_connect,
            xray_path: s.xray_path.clone(),
            asset_dir: s.asset_dir.clone(),
        }
    }
}

impl Settings {
    pub fn default_with_hwid(hwid: String) -> Self {
        Self {
            routing_mode: RoutingMode::BypassRu,
            tun_enabled: false,
            tun_interface: "jdeck0".to_string(),
            socks_port: 10808,
            http_port: 10809,
            auto_connect: true,
            hwid,
            xray_path: "/usr/bin/xray".to_string(),
            asset_dir: "/usr/share/xray".to_string(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SubUserInfo {
    pub upload: u64,
    pub download: u64,
    pub total: u64,
    pub expire: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SubInfoBanner {
    pub text: String,
    pub color: Option<String>,
    pub button_text: Option<String>,
    pub button_link: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subscription {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    pub send_hwid: bool,
    pub user_agent: String,
    pub format: String,
    pub last_updated: Option<u64>,
    pub user_info: Option<SubUserInfo>,
    pub announce: Option<String>,
    #[serde(default)]
    pub announce_url: Option<String>,
    #[serde(default)]
    pub support_url: Option<String>,
    #[serde(default)]
    pub web_page_url: Option<String>,
    #[serde(default)]
    pub update_interval_hours: Option<u32>,
    #[serde(default)]
    pub check_url: Option<String>,
    #[serde(default)]
    pub ping_type: Option<String>,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub always_hwid: bool,
    #[serde(default)]
    pub sub_info: Option<SubInfoBanner>,
}

/// Public subscription view exposed to Web UI / REST API (omits raw token URL).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SubscriptionView {
    pub id: Uuid,
    pub name: String,
    pub has_url: bool,
    pub send_hwid: bool,
    pub user_agent: String,
    pub format: String,
    pub last_updated: Option<u64>,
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
    pub sub_info: Option<SubInfoBanner>,
}

impl From<&Subscription> for SubscriptionView {
    fn from(s: &Subscription) -> Self {
        Self {
            id: s.id,
            name: s.name.clone(),
            has_url: !s.url.is_empty(),
            send_hwid: s.send_hwid,
            user_agent: s.user_agent.clone(),
            format: s.format.clone(),
            last_updated: s.last_updated,
            user_info: s.user_info.clone(),
            announce: s.announce.clone(),
            announce_url: s.announce_url.clone(),
            support_url: s.support_url.clone(),
            web_page_url: s.web_page_url.clone(),
            update_interval_hours: s.update_interval_hours,
            check_url: s.check_url.clone(),
            ping_type: s.ping_type.clone(),
            provider_id: s.provider_id.clone(),
            pinned: s.pinned,
            always_hwid: s.always_hwid,
            sub_info: s.sub_info.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProfilePayload {
    XrayJson { config: serde_json::Value },
    Outbound { outbound: serde_json::Value },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: Uuid,
    pub subscription_id: Option<Uuid>,
    pub name: String,
    pub protocol: String,
    pub address: String,
    pub port: u16,
    pub template_kind: String,
    pub payload: ProfilePayload,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProfileView {
    pub id: Uuid,
    pub subscription_id: Option<Uuid>,
    pub name: String,
    pub description: Option<String>,
    pub protocol: String,
    pub address: String,
    pub port: u16,
    pub template_kind: String,
}

impl From<&Profile> for ProfileView {
    fn from(p: &Profile) -> Self {
        let description = match &p.payload {
            ProfilePayload::XrayJson { config } => config
                .pointer("/meta/serverDescription")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            ProfilePayload::Outbound { .. } => None,
        };
        Self {
            id: p.id,
            subscription_id: p.subscription_id,
            name: p.name.clone(),
            description,
            protocol: p.protocol.clone(),
            address: p.address.clone(),
            port: p.port,
            template_kind: p.template_kind.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub schema_version: u32,
    pub settings: Settings,
    pub subscriptions: Vec<Subscription>,
    pub profiles: Vec<Profile>,
    pub last_profile_id: Option<Uuid>,
}

impl AppConfig {
    pub fn new(hwid: String) -> Self {
        Self {
            schema_version: 1,
            settings: Settings::default_with_hwid(hwid),
            subscriptions: Vec::new(),
            profiles: Vec::new(),
            last_profile_id: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TrafficSample {
    pub rx_bps: u64,
    pub tx_bps: u64,
    pub rx_total: u64,
    pub tx_total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct LogEntry {
    pub ts: u64,
    pub level: String,
    pub source: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SystemHealth {
    pub xray_found: bool,
    pub xray_version: Option<String>,
    pub xray_has_tun_caps: bool,
    pub dns_ok: bool,
    pub dns_mode: String,
    pub geosite_found: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AppSnapshot {
    pub status: ConnectionStatus,
    pub status_message: Option<String>,
    pub active_profile_id: Option<Uuid>,
    pub active_pid: Option<u32>,
    pub connected_since: Option<u64>,
    pub settings: SettingsView,
    pub subscriptions: Vec<SubscriptionView>,
    pub profiles: Vec<ProfileView>,
    pub latencies: HashMap<String, Option<u32>>,
    pub traffic: TrafficSample,
    pub health: SystemHealth,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[ts(export)]
pub enum SseMessage {
    State(Box<AppSnapshot>),
    Log(LogEntry),
    Traffic(TrafficSample),
    Latency { profile_id: Uuid, ms: Option<u32> },
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct AddSubscriptionReq {
    pub input: String,
    pub name: Option<String>,
    pub send_hwid: Option<bool>,
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct UpdateSubscriptionReq {
    pub name: Option<String>,
    pub send_hwid: Option<bool>,
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct UpdateSettingsReq {
    pub routing_mode: Option<RoutingMode>,
    pub tun_enabled: Option<bool>,
    pub auto_connect: Option<bool>,
    pub socks_port: Option<u16>,
    pub http_port: Option<u16>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ApiError {
    pub error: String,
}

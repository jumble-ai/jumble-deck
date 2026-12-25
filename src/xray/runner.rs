use std::collections::{HashMap, VecDeque};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, RwLock, Semaphore, broadcast};
use uuid::Uuid;

use crate::model::{
    AppConfig, AppSnapshot, ConnectionStatus, LogEntry, Profile, ProfileView, RoutingMode,
    Settings, SettingsView, SseMessage, Subscription, SubscriptionView, SystemHealth,
    TrafficSample,
};
use crate::store::{atomic_write, now_unix, runtime_dir, save, write_secret_file};
use crate::sub::{DEFAULT_USER_AGENT, fetch_subscription, is_public_ip, is_safe_public_url, parse_subscription_body};
use crate::suspend::physical_default_interface;
use crate::xray::config::{bind_outbounds_to_interface, build_runnable_config, redact_config};

const MAX_LOGS: usize = 500;
const PROBE_URL: &str = "https://connectivitycheck.gstatic.com/generate_204";

struct RunningProc {
    child: Child,
    pid: u32,
    iface: Option<String>,
}

pub struct AppState {
    pub config: RwLock<AppConfig>,
    pub status: RwLock<ConnectionStatus>,
    pub status_message: RwLock<Option<String>>,
    pub active_profile_id: RwLock<Option<Uuid>>,
    pub connected_since: RwLock<Option<u64>>,
    pub active_config_json: RwLock<Option<Value>>,
    pub latencies: RwLock<HashMap<String, Option<u32>>>,
    pub traffic: RwLock<TrafficSample>,
    pub logs: RwLock<VecDeque<LogEntry>>,
    pub health: RwLock<SystemHealth>,
    proc: Mutex<Option<RunningProc>>,
    lifecycle: Mutex<()>,
    ping_sem: Semaphore,
    pub events: broadcast::Sender<SseMessage>,
}

impl AppState {
    pub fn new(config: AppConfig) -> Arc<Self> {
        let health = probe_health(&config.settings);
        let (tx, _) = broadcast::channel(256);
        Arc::new(Self {
            config: RwLock::new(config),
            status: RwLock::new(ConnectionStatus::Disconnected),
            status_message: RwLock::new(None),
            active_profile_id: RwLock::new(None),
            connected_since: RwLock::new(None),
            active_config_json: RwLock::new(None),
            latencies: RwLock::new(HashMap::new()),
            traffic: RwLock::new(TrafficSample {
                rx_bps: 0,
                tx_bps: 0,
                rx_total: 0,
                tx_total: 0,
            }),
            logs: RwLock::new(VecDeque::with_capacity(MAX_LOGS)),
            health: RwLock::new(health),
            proc: Mutex::new(None),
            lifecycle: Mutex::new(()),
            ping_sem: Semaphore::new(4),
            events: tx,
        })
    }

    pub async fn refresh_health(&self) {
        let settings = self.config.read().await.settings.clone();
        if let Ok(fresh) = tokio::task::spawn_blocking(move || probe_health(&settings)).await {
            *self.health.write().await = fresh;
        }
    }

    pub async fn push_log(&self, level: &str, source: &str, message: impl Into<String>) {
        let entry = LogEntry {
            ts: now_unix(),
            level: level.to_string(),
            source: source.to_string(),
            message: message.into(),
        };
        {
            let mut logs = self.logs.write().await;
            if logs.len() >= MAX_LOGS {
                logs.pop_front();
            }
            logs.push_back(entry.clone());
        }
        let _ = self.events.send(SseMessage::Log(entry));
    }

    pub async fn snapshot(&self) -> AppSnapshot {
        let cfg = self.config.read().await;
        let status = *self.status.read().await;
        let status_message = self.status_message.read().await.clone();
        let active_profile_id = *self.active_profile_id.read().await;
        let connected_since = *self.connected_since.read().await;
        let latencies = self.latencies.read().await.clone();
        let traffic = self.traffic.read().await.clone();
        let health = self.health.read().await.clone();
        let active_pid = self.proc.lock().await.as_ref().map(|p| p.pid);

        AppSnapshot {
            status,
            status_message,
            active_profile_id,
            active_pid,
            connected_since,
            settings: SettingsView::from(&cfg.settings),
            subscriptions: cfg.subscriptions.iter().map(SubscriptionView::from).collect(),
            profiles: cfg.profiles.iter().map(ProfileView::from).collect(),
            latencies,
            traffic,
            health,
        }
    }

    pub async fn broadcast_state(&self) {
        let snap = self.snapshot().await;
        let _ = self.events.send(SseMessage::State(Box::new(snap)));
    }

    pub async fn active_config_redacted(&self) -> Option<Value> {
        self.active_config_json
            .read()
            .await
            .clone()
            .map(redact_config)
    }

    pub async fn connect(self: &Arc<Self>, profile_id: Uuid) -> Result<()> {
        let _guard = self.lifecycle.lock().await;
        self.refresh_health().await;

        let (profile, settings) = {
            let cfg = self.config.read().await;
            let profile = cfg
                .profiles
                .iter()
                .find(|p| p.id == profile_id)
                .cloned()
                .context("profile not found")?;
            (profile, cfg.settings.clone())
        };

        *self.status.write().await = ConnectionStatus::Connecting;
        *self.status_message.write().await = Some(format!("Connecting to {}…", profile.name));
        self.broadcast_state().await;
        self.push_log("info", "deck", format!("Connecting to {} ({})", profile.name, profile.protocol))
            .await;

        let xray_cfg = build_runnable_config(&profile, &settings, None);
        let rt_dir = runtime_dir()?;
        let cfg_path = rt_dir.join("xray.json");
        let cfg_bytes = serde_json::to_vec_pretty(&xray_cfg)?;
        atomic_write(&cfg_path, &cfg_bytes)?;

        // Preflight validate before stopping existing tunnel
        let check = Command::new(&settings.xray_path)
            .args(["run", "-test", "-c"])
            .arg(&cfg_path)
            .env("XRAY_LOCATION_ASSET", &settings.asset_dir)
            .output()
            .await
            .with_context(|| format!("failed to run {}", settings.xray_path))?;

        if !check.status.success() {
            let err = String::from_utf8_lossy(&check.stderr).trim().to_string();
            let err = if err.is_empty() {
                String::from_utf8_lossy(&check.stdout).trim().to_string()
            } else {
                err
            };
            *self.status.write().await = ConnectionStatus::Error;
            *self.status_message.write().await = Some(format!("Xray config rejected: {err}"));
            self.push_log("error", "xray", format!("Config validation failed: {err}"))
                .await;
            self.broadcast_state().await;
            bail!("xray -test failed: {err}");
        }

        // Stop previous xray process cleanly
        self.stop_process_only().await;

        let mut child = Command::new(&settings.xray_path)
            .args(["run", "-c"])
            .arg(&cfg_path)
            .env("XRAY_LOCATION_ASSET", &settings.asset_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("spawning {}", settings.xray_path))?;

        let pid = child.id().context("xray process has no PID")?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        if let Some(out) = stdout {
            let state = Arc::clone(self);
            tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let level = classify_xray_log(&line);
                    state.push_log(level, "xray", line).await;
                }
            });
        }
        if let Some(err) = stderr {
            let state = Arc::clone(self);
            tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let level = classify_xray_log(&line);
                    state.push_log(level, "xray", line).await;
                }
            });
        }

        // Wait briefly to catch immediate startup crash (e.g. missing CAP_NET_ADMIN for TUN)
        tokio::time::sleep(Duration::from_millis(350)).await;
        if let Ok(Some(exit)) = child.try_wait() {
            *self.status.write().await = ConnectionStatus::Error;
            *self.status_message.write().await =
                Some(format!("Xray exited immediately ({exit}) — check logs"));
            *self.active_profile_id.write().await = None;
            self.push_log("error", "deck", format!("Xray exited immediately: {exit}"))
                .await;
            self.broadcast_state().await;
            bail!("xray exited immediately ({exit})");
        }

        {
            let mut guard = self.proc.lock().await;
            *guard = Some(RunningProc {
                child,
                pid,
                iface: settings.tun_enabled.then(|| settings.tun_interface.clone()),
            });
        }

        {
            let mut cfg = self.config.write().await;
            cfg.last_profile_id = Some(profile_id);
            let _ = save(&cfg);
        }

        *self.active_profile_id.write().await = Some(profile_id);
        *self.connected_since.write().await = Some(now_unix());
        *self.active_config_json.write().await = Some(xray_cfg);
        *self.status.write().await = ConnectionStatus::Connected;
        *self.status_message.write().await = Some(format!("Connected to {}", profile.name));
        self.push_log("info", "deck", format!("Connected to {} (PID {pid})", profile.name))
            .await;
        self.broadcast_state().await;

        // Spawn process exit watcher
        let state = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let exited = {
                    let mut guard = state.proc.lock().await;
                    match guard.as_mut() {
                        Some(p) if p.pid == pid => match p.child.try_wait() {
                            Ok(Some(st)) => {
                                *guard = None;
                                Some(st)
                            }
                            _ => None,
                        },
                        _ => break,
                    }
                };
                if let Some(st) = exited {
                    let cur = *state.status.read().await;
                    if cur == ConnectionStatus::Connected {
                        *state.status.write().await = ConnectionStatus::Error;
                        *state.status_message.write().await =
                            Some(format!("Xray stopped unexpectedly ({st})"));
                        *state.active_profile_id.write().await = None;
                        *state.connected_since.write().await = None;
                        state
                            .push_log("error", "deck", format!("Xray PID {pid} exited unexpectedly: {st}"))
                            .await;
                        state.broadcast_state().await;
                    }
                    break;
                }
            }
        });

        Ok(())
    }

    pub async fn disconnect(&self) {
        let _guard = self.lifecycle.lock().await;
        self.stop_process_only().await;
        *self.status.write().await = ConnectionStatus::Disconnected;
        *self.status_message.write().await = None;
        *self.active_profile_id.write().await = None;
        *self.connected_since.write().await = None;
        *self.active_config_json.write().await = None;
        *self.traffic.write().await = TrafficSample {
            rx_bps: 0,
            tx_bps: 0,
            rx_total: 0,
            tx_total: 0,
        };
        self.push_log("info", "deck", "Disconnected").await;
        self.broadcast_state().await;
    }

    pub async fn reconnect(self: &Arc<Self>) -> Result<()> {
        let target = (*self.active_profile_id.read().await)
            .or(self.config.read().await.last_profile_id)
            .context("no active or previous profile to reconnect")?;
        self.connect(target).await
    }

    async fn stop_process_only(&self) {
        let proc = { self.proc.lock().await.take() };
        let Some(mut running) = proc else {
            return;
        };

        // Graceful SIGTERM so Xray's Close() cleanly reverts resolvectl & TUN routes
        if let Ok(pid) = libc::pid_t::try_from(running.pid)
            && pid > 1
        {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }

        let exited = tokio::time::timeout(Duration::from_secs(3), running.child.wait()).await;
        if exited.is_err() {
            let _ = running.child.kill().await;
            let _ = running.child.wait().await;
            if let Some(iface) = running.iface {
                let _ = Command::new("resolvectl").args(["revert", &iface]).status().await;
            }
        }
    }

    pub async fn add_subscription(
        &self,
        input: String,
        name: Option<String>,
        send_hwid: Option<bool>,
        user_agent: Option<String>,
    ) -> Result<SubscriptionView> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            bail!("empty subscription URL or share link");
        }

        // Direct share link(s) or inline Xray JSON pasted
        if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
            let (format, profiles) = parse_subscription_body(trimmed, None)?;
            let count = profiles.len();
            let sub = Subscription {
                id: Uuid::new_v4(),
                name: name.unwrap_or_else(|| "Manual import".to_string()),
                url: String::new(),
                send_hwid: false,
                user_agent: String::new(),
                format,
                last_updated: Some(now_unix()),
                user_info: None,
                announce: None,
                announce_url: None,
                support_url: None,
                web_page_url: None,
                update_interval_hours: None,
                check_url: None,
                ping_type: None,
                provider_id: None,
                pinned: false,
                always_hwid: false,
                sub_info: None,
            };
            let mut profiles = profiles;
            for p in &mut profiles {
                p.subscription_id = Some(sub.id);
            }
            {
                let mut cfg = self.config.write().await;
                cfg.subscriptions.push(sub.clone());
                cfg.profiles.extend(profiles);
                save(&cfg)?;
            }
            self.push_log("info", "sub", format!("Imported {count} manual profile(s)"))
                .await;
            self.broadcast_state().await;
            return Ok(SubscriptionView::from(&sub));
        }

        let sub_id = Uuid::new_v4();
        let host_fallback = url::Url::parse(trimmed)
            .ok()
            .and_then(|u| u.host_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| "Subscription".to_string());
        let send_hwid = send_hwid.unwrap_or(true);
        let ua = user_agent
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_USER_AGENT.to_string());

        let (hwid, socks_port) = {
            let cfg = self.config.read().await;
            let connected = *self.status.read().await == ConnectionStatus::Connected;
            (cfg.settings.hwid.clone(), connected.then_some(cfg.settings.socks_port))
        };

        self.push_log("info", "sub", format!("Fetching subscription {host_fallback}…"))
            .await;

        let fetched = match fetch_subscription(trimmed, sub_id, send_hwid, &hwid, &ua, None).await {
            Ok(f) => f,
            Err(first_err) if socks_port.is_some() => {
                fetch_subscription(trimmed, sub_id, send_hwid, &hwid, &ua, socks_port)
                    .await
                    .map_err(|_| first_err)?
            }
            Err(e) => return Err(e),
        };

        let sub = Subscription {
            id: sub_id,
            name: name
                .filter(|s| !s.trim().is_empty())
                .or(fetched.title)
                .unwrap_or(host_fallback),
            url: fetched.new_url.unwrap_or_else(|| trimmed.to_string()),
            send_hwid: send_hwid || fetched.always_hwid,
            user_agent: ua,
            format: fetched.format.clone(),
            last_updated: Some(now_unix()),
            user_info: fetched.user_info,
            announce: fetched.announce,
            announce_url: fetched.announce_url,
            support_url: fetched.support_url,
            web_page_url: fetched.web_page_url,
            update_interval_hours: fetched.update_interval_hours,
            check_url: fetched.check_url,
            ping_type: fetched.ping_type,
            provider_id: fetched.provider_id,
            pinned: fetched.pinned,
            always_hwid: fetched.always_hwid,
            sub_info: fetched.sub_info,
        };

        let count = fetched.profiles.len();
        {
            let mut cfg = self.config.write().await;
            cfg.subscriptions.push(sub.clone());
            cfg.profiles.extend(fetched.profiles);
            save(&cfg)?;
        }

        self.push_log(
            "info",
            "sub",
            format!("Added {} ({}, {count} profiles)", sub.name, sub.format),
        )
        .await;
        self.broadcast_state().await;
        Ok(SubscriptionView::from(&sub))
    }

    pub async fn refresh_subscription(&self, sub_id: Uuid) -> Result<usize> {
        let (sub, hwid, socks_port) = {
            let cfg = self.config.read().await;
            let sub = cfg
                .subscriptions
                .iter()
                .find(|s| s.id == sub_id)
                .cloned()
                .context("subscription not found")?;
            let connected = *self.status.read().await == ConnectionStatus::Connected;
            (
                sub,
                cfg.settings.hwid.clone(),
                connected.then_some(cfg.settings.socks_port),
            )
        };

        if sub.url.is_empty() {
            bail!("manual import has no URL to refresh");
        }

        self.push_log("info", "sub", format!("Refreshing {}…", sub.name))
            .await;

        let effective_hwid = sub.send_hwid || sub.always_hwid;
        let fetched = match fetch_subscription(
            &sub.url,
            sub.id,
            effective_hwid,
            &hwid,
            &sub.user_agent,
            None,
        )
        .await
        {
            Ok(f) => f,
            Err(first_err) if socks_port.is_some() => fetch_subscription(
                &sub.url,
                sub.id,
                effective_hwid,
                &hwid,
                &sub.user_agent,
                socks_port,
            )
            .await
            .map_err(|_| first_err)?,
            Err(e) => return Err(e),
        };

        // Preserve existing profile IDs when names match (consume each ID once to prevent duplicate UUIDs)
        let active_id = *self.active_profile_id.read().await;
        let count = fetched.profiles.len();
        let mut active_removed = false;
        {
            let mut cfg = self.config.write().await;
            let mut old_ids: HashMap<String, VecDeque<Uuid>> = HashMap::new();
            for p in cfg
                .profiles
                .iter()
                .filter(|p| p.subscription_id == Some(sub_id))
            {
                old_ids.entry(p.name.clone()).or_default().push_back(p.id);
            }

            let mut new_profiles = fetched.profiles;
            for p in &mut new_profiles {
                if let Some(queue) = old_ids.get_mut(&p.name)
                    && let Some(old_id) = queue.pop_front()
                {
                    p.id = old_id;
                }
            }

            cfg.profiles.retain(|p| p.subscription_id != Some(sub_id));
            cfg.profiles.extend(new_profiles);

            if let Some(s) = cfg.subscriptions.iter_mut().find(|s| s.id == sub_id) {
                s.format = fetched.format;
                s.last_updated = Some(now_unix());
                s.user_info = fetched.user_info;
                s.announce = fetched.announce;
                s.announce_url = fetched.announce_url;
                s.support_url = fetched.support_url;
                s.web_page_url = fetched.web_page_url;
                s.update_interval_hours = fetched.update_interval_hours;
                s.check_url = fetched.check_url;
                s.ping_type = fetched.ping_type;
                s.provider_id = fetched.provider_id;
                s.pinned = fetched.pinned;
                s.always_hwid = fetched.always_hwid;
                s.sub_info = fetched.sub_info;
                if fetched.always_hwid {
                    s.send_hwid = true;
                }
                if let Some(new_url) = fetched.new_url {
                    s.url = new_url;
                }
                if let Some(t) = fetched.title {
                    s.name = t;
                }
            }
            if let Some(aid) = active_id
                && !cfg.profiles.iter().any(|p| p.id == aid)
            {
                active_removed = true;
            }
            save(&cfg)?;
        }

        if active_removed {
            self.disconnect().await;
        }

        self.push_log("info", "sub", format!("Updated {} ({count} profiles)", sub.name))
            .await;
        self.broadcast_state().await;
        Ok(count)
    }

    pub async fn update_subscription(
        &self,
        sub_id: Uuid,
        name: Option<String>,
        send_hwid: Option<bool>,
        user_agent: Option<String>,
    ) -> Result<SubscriptionView> {
        let updated = {
            let mut cfg = self.config.write().await;
            let s = cfg
                .subscriptions
                .iter_mut()
                .find(|s| s.id == sub_id)
                .context("subscription not found")?;
            if let Some(n) = name
                && !n.trim().is_empty()
            {
                s.name = n.trim().to_string();
            }
            if let Some(h) = send_hwid {
                s.send_hwid = h;
            }
            if let Some(ua) = user_agent
                && !ua.trim().is_empty()
            {
                s.user_agent = ua.trim().to_string();
            }
            let view = SubscriptionView::from(&*s);
            save(&cfg)?;
            view
        };
        self.broadcast_state().await;
        Ok(updated)
    }

    pub async fn delete_subscription(&self, sub_id: Uuid) -> Result<()> {
        let should_disconnect = {
            let active = *self.active_profile_id.read().await;
            let cfg = self.config.read().await;
            active.is_some_and(|aid| {
                cfg.profiles
                    .iter()
                    .any(|p| p.id == aid && p.subscription_id == Some(sub_id))
            })
        };
        if should_disconnect {
            self.disconnect().await;
        }
        {
            let mut cfg = self.config.write().await;
            cfg.subscriptions.retain(|s| s.id != sub_id);
            cfg.profiles.retain(|p| p.subscription_id != Some(sub_id));
            save(&cfg)?;
        }
        self.push_log("info", "sub", "Subscription removed").await;
        self.broadcast_state().await;
        Ok(())
    }

    pub async fn update_settings(
        self: &Arc<Self>,
        routing_mode: Option<RoutingMode>,
        tun_enabled: Option<bool>,
        auto_connect: Option<bool>,
        socks_port: Option<u16>,
        http_port: Option<u16>,
    ) -> Result<()> {
        let mut need_reconnect = false;
        let mut changes: Vec<String> = Vec::new();
        {
            let mut cfg = self.config.write().await;
            let next_socks = socks_port.unwrap_or(cfg.settings.socks_port);
            let next_http = http_port.unwrap_or(cfg.settings.http_port);
            if next_socks == 0 || next_http == 0 {
                bail!("proxy ports must be in 1..=65535");
            }
            if next_socks == next_http {
                bail!("socks_port and http_port must differ");
            }
            if let Some(m) = routing_mode
                && cfg.settings.routing_mode != m
            {
                cfg.settings.routing_mode = m;
                need_reconnect = true;
                let label = match m {
                    RoutingMode::BypassRu => "Smart",
                    RoutingMode::Global => "Global",
                };
                changes.push(format!("routing={label}"));
            }
            if let Some(t) = tun_enabled
                && cfg.settings.tun_enabled != t
            {
                cfg.settings.tun_enabled = t;
                need_reconnect = true;
                changes.push(format!("mode={}", if t { "TUN" } else { "SOCKS" }));
            }
            if let Some(a) = auto_connect
                && cfg.settings.auto_connect != a
            {
                cfg.settings.auto_connect = a;
                changes.push(format!("auto_connect={}", if a { "ON" } else { "OFF" }));
            }
            if let Some(sp) = socks_port
                && cfg.settings.socks_port != sp
            {
                cfg.settings.socks_port = sp;
                need_reconnect = true;
                changes.push(format!("socks_port={sp}"));
            }
            if let Some(hp) = http_port
                && cfg.settings.http_port != hp
            {
                cfg.settings.http_port = hp;
                need_reconnect = true;
                changes.push(format!("http_port={hp}"));
            }
            save(&cfg)?;
        }

        if !changes.is_empty() {
            self.push_log("info", "settings", format!("Updated {}", changes.join(", ")))
                .await;
        }

        self.refresh_health().await;

        let is_connected = *self.status.read().await == ConnectionStatus::Connected;
        if need_reconnect && is_connected {
            self.reconnect().await?;
        } else {
            self.broadcast_state().await;
        }
        Ok(())
    }

    pub async fn ping_profile(&self, profile_id: Uuid) -> Option<u32> {
        let _permit = self.ping_sem.acquire().await.ok()?;
        let (profile, settings, is_active, check_url) = {
            let cfg = self.config.read().await;
            let p = cfg.profiles.iter().find(|p| p.id == profile_id).cloned()?;
            let is_active = *self.active_profile_id.read().await == Some(profile_id)
                && *self.status.read().await == ConnectionStatus::Connected;
            let check_url = p
                .subscription_id
                .and_then(|sid| cfg.subscriptions.iter().find(|s| s.id == sid))
                .and_then(|s| s.check_url.clone())
                .unwrap_or_else(|| PROBE_URL.to_string());
            (p, cfg.settings.clone(), is_active, check_url)
        };

        let ms = if is_active {
            measure_http_via_socks(settings.socks_port, &check_url).await
        } else {
            // If system TUN is currently active and xray has CAP_NET_RAW, bind the ephemeral probe
            // to the physical default interface so we measure direct server latency (no double VPN).
            let active_tun_iface = self.proc.lock().await.as_ref().and_then(|p| p.iface.clone());
            let has_caps = self.health.read().await.xray_has_tun_caps;
            let bypass_iface = active_tun_iface
                .filter(|_| has_caps)
                .and_then(|tun| physical_default_interface(&tun));
            measure_profile_ephemeral(&profile, &settings, &check_url, bypass_iface.as_deref())
                .await
        };

        self.latencies
            .write()
            .await
            .insert(profile_id.to_string(), ms);
        let _ = self.events.send(SseMessage::Latency { profile_id, ms });
        ms
    }

    pub async fn start_auto_refresh_loop(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(300)).await;
            let now = now_unix();
            let due_ids: Vec<Uuid> = {
                let cfg = self.config.read().await;
                cfg.subscriptions
                    .iter()
                    .filter_map(|s| {
                        let hours = s.update_interval_hours? as u64;
                        if s.url.is_empty() {
                            return None;
                        }
                        let last = s.last_updated.unwrap_or(0);
                        (now.saturating_sub(last) >= hours * 3600).then_some(s.id)
                    })
                    .collect()
            };
            for id in due_ids {
                if let Err(e) = self.refresh_subscription(id).await {
                    self.push_log("warn", "sub", format!("Auto-refresh failed: {e}"))
                        .await;
                }
            }
        }
    }

    pub async fn start_traffic_loop(self: Arc<Self>) {
        let mut prev: Option<(String, u64, u64)> = None;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let iface = {
                let guard = self.proc.lock().await;
                guard.as_ref().and_then(|p| p.iface.clone())
            };
            let Some(iface) = iface else {
                prev = None;
                continue;
            };
            if let Some((rx, tx)) = read_net_stats(&iface) {
                let (rx_bps, tx_bps) = match &prev {
                    Some((prev_if, prx, ptx)) if prev_if == &iface => {
                        (rx.saturating_sub(*prx), tx.saturating_sub(*ptx))
                    }
                    _ => (0, 0),
                };
                prev = Some((iface, rx, tx));
                let sample = TrafficSample {
                    rx_bps,
                    tx_bps,
                    rx_total: rx,
                    tx_total: tx,
                };
                *self.traffic.write().await = sample.clone();
                let _ = self.events.send(SseMessage::Traffic(sample));
            }
        }
    }
}

async fn measure_http_via_socks(port: u16, url: &str) -> Option<u32> {
    let proxy = reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}")).ok()?;
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 || !is_safe_public_url(attempt.url().as_str()) {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .timeout(Duration::from_secs(5))
        .build()
        .ok()?;

    // Request 1: warm-up (establishes proxy tunnel + remote TLS keep-alive). Fails fast if unreachable.
    let warm = client.get(url).send().await.ok()?;
    if !(warm.status().is_success() || warm.status().as_u16() == 204) {
        return None;
    }
    let _ = warm.bytes().await;

    // Request 2: measure actual 1-RTT HTTP round-trip over the established tunnel.
    let start = Instant::now();
    let resp = client.get(url).send().await.ok()?;
    if resp.status().is_success() || resp.status().as_u16() == 204 {
        Some(start.elapsed().as_millis() as u32)
    } else {
        None
    }
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn measure_profile_ephemeral(
    profile: &Profile,
    settings: &Settings,
    check_url: &str,
    bypass_iface: Option<&str>,
) -> Option<u32> {
    let port = free_loopback_port()?;
    let mut cfg = build_runnable_config(profile, settings, Some(port));
    if let Some(iface) = bypass_iface {
        bind_outbounds_to_interface(&mut cfg, iface);
    }
    let rt_dir = runtime_dir().ok()?;
    let cfg_path = rt_dir.join(format!("probe-{}.json", Uuid::new_v4().simple()));
    let cfg_bytes = serde_json::to_vec(&cfg).ok()?;
    write_secret_file(&cfg_path, &cfg_bytes).ok()?;
    let _cleanup = TempFileGuard(cfg_path.clone());

    let mut child = Command::new(&settings.xray_path)
        .args(["run", "-c"])
        .arg(&cfg_path)
        .env("XRAY_LOCATION_ASSET", &settings.asset_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;

    // Wait for SOCKS5 port to open (up to 1.5s)
    let mut ready = false;
    for _ in 0..30 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let ms = if ready {
        measure_http_via_socks(port, check_url).await
    } else {
        None
    };

    let _ = child.kill().await;
    let _ = child.wait().await;
    ms
}

fn free_loopback_port() -> Option<u16> {
    TcpListener::bind(("127.0.0.1", 0))
        .ok()
        .and_then(|l| l.local_addr().ok())
        .map(|a| a.port())
}

fn read_net_stats(iface: &str) -> Option<(u64, u64)> {
    let rx = std::fs::read_to_string(format!("/sys/class/net/{iface}/statistics/rx_bytes"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let tx = std::fs::read_to_string(format!("/sys/class/net/{iface}/statistics/tx_bytes"))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some((rx, tx))
}

fn classify_xray_log(line: &str) -> &'static str {
    let lower = line.to_ascii_lowercase();
    if lower.contains("[error]") || lower.contains("failed") || lower.contains("panic") {
        "error"
    } else if lower.contains("[warning]") || lower.contains("warn") {
        "warn"
    } else {
        "info"
    }
}

pub fn probe_health(settings: &Settings) -> SystemHealth {
    let xray_exists = Path::new(&settings.xray_path).exists();
    let xray_version = if xray_exists {
        std::process::Command::new(&settings.xray_path)
            .arg("version")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
    } else {
        None
    };

    let xray_has_tun_caps = if xray_exists {
        std::process::Command::new("getcap")
            .arg(&settings.xray_path)
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .is_some_and(|s| s.contains("cap_net_admin"))
    } else {
        false
    };

    let (dns_ok, dns_mode) = detect_dns_status();

    let geosite_found = Path::new(&settings.asset_dir).join("geosite.dat").exists();

    SystemHealth {
        xray_found: xray_exists,
        xray_version,
        xray_has_tun_caps,
        dns_ok,
        dns_mode,
        geosite_found,
    }
}

fn detect_dns_status() -> (bool, String) {
    if Path::new("/run/systemd/resolve/io.systemd.Resolve").exists() {
        return (true, "systemd-resolved".to_string());
    }
    let resolv = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    classify_resolv_conf(&resolv)
}

fn classify_resolv_conf(contents: &str) -> (bool, String) {
    let first_ns = contents.lines().find_map(|line| {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.starts_with(';') {
            return None;
        }
        let mut parts = trimmed.split_whitespace();
        if parts.next() == Some("nameserver") {
            parts.next().and_then(|s| s.parse::<std::net::IpAddr>().ok())
        } else {
            None
        }
    });

    match first_ns {
        Some(ip) if is_public_ip(ip) => (true, "TUN :53".to_string()),
        Some(_) => (false, "LAN DNS only".to_string()),
        None => (false, "no DNS".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_resolv_conf_dns_modes() {
        let nm_public = "# Generated by NetworkManager\nnameserver 1.1.1.1\nnameserver 192.168.31.1\n";
        assert_eq!(classify_resolv_conf(nm_public), (true, "TUN :53".to_string()));

        let lan_only = "nameserver 192.168.1.1\n";
        assert_eq!(
            classify_resolv_conf(lan_only),
            (false, "LAN DNS only".to_string())
        );

        let mapped_v6 = "nameserver ::ffff:192.168.1.1\n";
        assert_eq!(
            classify_resolv_conf(mapped_v6),
            (false, "LAN DNS only".to_string())
        );

        let empty = "# empty\n";
        assert_eq!(classify_resolv_conf(empty), (false, "no DNS".to_string()));
    }

    #[tokio::test]
    async fn update_settings_rejects_invalid_ports() {
        let state = AppState::new(AppConfig::new("jd-test".into()));
        assert!(
            state
                .update_settings(None, None, None, Some(0), None)
                .await
                .is_err()
        );
        assert!(
            state
                .update_settings(None, None, None, Some(10809), Some(10809))
                .await
                .is_err()
        );
    }
}

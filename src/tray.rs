use std::process::{Command, Stdio};
use std::sync::Arc;

use anyhow::{Context, Result};
use ksni::{Category, Icon, MenuItem, Status, ToolTip, Tray, TrayMethods};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::broadcast::error::RecvError;

use crate::model::{AppSnapshot, ConnectionStatus, RoutingMode, SseMessage};
use crate::xray::runner::AppState;

const ICON_CONNECTED_64: &[u8] = include_bytes!("../deploy/icons/tray-connected-64.argb");
const ICON_CONNECTED_128: &[u8] = include_bytes!("../deploy/icons/tray-connected-128.argb");
const ICON_IDLE_64: &[u8] = include_bytes!("../deploy/icons/tray-idle-64.argb");
const ICON_IDLE_128: &[u8] = include_bytes!("../deploy/icons/tray-idle-128.argb");

const MENU_ICON_CONNECTED: &[u8] = include_bytes!("../deploy/icons/menu-status-connected.png");
const MENU_ICON_BUSY: &[u8] = include_bytes!("../deploy/icons/menu-status-busy.png");
const MENU_ICON_IDLE: &[u8] = include_bytes!("../deploy/icons/menu-status-idle.png");

struct DeckTray {
    state: Arc<AppState>,
    rt: TokioHandle,
    url: String,
    status: ConnectionStatus,
    active_name: Option<String>,
    routing_mode: RoutingMode,
}

impl DeckTray {
    fn sync(&mut self, snap: &AppSnapshot) {
        self.status = snap.status;
        self.routing_mode = snap.settings.routing_mode;
        self.active_name = snap
            .active_profile_id
            .and_then(|id| snap.profiles.iter().find(|p| p.id == id))
            .map(|p| p.name.clone());
    }

    fn is_connected(&self) -> bool {
        self.status == ConnectionStatus::Connected
    }
}

impl Tray for DeckTray {
    fn id(&self) -> String {
        "jumble-deck".to_string()
    }

    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    fn title(&self) -> String {
        "JumbleDeck".to_string()
    }

    fn status(&self) -> Status {
        Status::Active
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let (d64, d128) = if self.is_connected() {
            (ICON_CONNECTED_64, ICON_CONNECTED_128)
        } else {
            (ICON_IDLE_64, ICON_IDLE_128)
        };
        vec![
            Icon {
                width: 64,
                height: 64,
                data: d64.to_vec(),
            },
            Icon {
                width: 128,
                height: 128,
                data: d128.to_vec(),
            },
        ]
    }

    fn tool_tip(&self) -> ToolTip {
        let desc = match (&self.status, &self.active_name) {
            (ConnectionStatus::Connected, Some(name)) => {
                let mode = match self.routing_mode {
                    RoutingMode::BypassRu => "Smart",
                    RoutingMode::Global => "Global",
                };
                format!("Подключён: {name} ({mode})")
            }
            (ConnectionStatus::Connecting | ConnectionStatus::Reconnecting, _) => {
                "Подключение…".to_string()
            }
            (ConnectionStatus::Error, _) => "Ошибка подключения".to_string(),
            _ => "Отключён — нажмите, чтобы открыть".to_string(),
        };
        ToolTip {
            title: "JumbleDeck".to_string(),
            description: desc,
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32, xdg_token: Option<String>) {
        if let Err(e) = open_in_default_browser(&self.url, xdg_token.as_deref()) {
            tracing::warn!("Failed to open browser from tray: {e}");
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        use ksni::menu::*;

        let (status_label, status_icon) = match (&self.status, &self.active_name) {
            (ConnectionStatus::Connected, Some(name)) => (name.clone(), MENU_ICON_CONNECTED),
            (ConnectionStatus::Connecting | ConnectionStatus::Reconnecting, _) => {
                ("Подключение…".to_string(), MENU_ICON_BUSY)
            }
            _ => ("Отключён".to_string(), MENU_ICON_IDLE),
        };

        let mut items: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: status_label,
                icon_data: status_icon.to_vec(),
                activate: Box::new(|this: &mut Self, token| {
                    if let Err(e) = open_in_default_browser(&this.url, token.as_deref()) {
                        tracing::warn!("Failed to open browser from tray menu: {e}");
                    }
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Открыть JumbleDeck".to_string(),
                icon_name: "internet-web-browser".to_string(),
                activate: Box::new(|this: &mut Self, token| {
                    if let Err(e) = open_in_default_browser(&this.url, token.as_deref()) {
                        tracing::warn!("Failed to open browser from tray menu: {e}");
                    }
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ];

        if self.is_connected() {
            items.push(
                StandardItem {
                    label: "Отключить VPN".to_string(),
                    icon_name: "network-disconnect".to_string(),
                    activate: Box::new(|this: &mut Self, _| {
                        let st = Arc::clone(&this.state);
                        this.rt.spawn(async move {
                            st.disconnect().await;
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );
            items.push(
                StandardItem {
                    label: "Переподключить".to_string(),
                    icon_name: "view-refresh".to_string(),
                    activate: Box::new(|this: &mut Self, _| {
                        let st = Arc::clone(&this.state);
                        this.rt.spawn(async move {
                            let _ = st.reconnect().await;
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );
        } else {
            items.push(
                StandardItem {
                    label: "Подключить VPN".to_string(),
                    icon_name: "network-connect".to_string(),
                    activate: Box::new(|this: &mut Self, _| {
                        let st = Arc::clone(&this.state);
                        this.rt.spawn(async move {
                            let _ = st.reconnect().await;
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        let mode_label = match self.routing_mode {
            RoutingMode::BypassRu => "Smart",
            RoutingMode::Global => "Global",
        };
        let selected_mode = match self.routing_mode {
            RoutingMode::BypassRu => 0,
            RoutingMode::Global => 1,
        };

        items.push(MenuItem::Separator);
        items.push(
            Submenu {
                label: format!("Режим: {mode_label}"),
                icon_name: "preferences-system-network".to_string(),
                submenu: vec![
                    RadioGroup {
                        selected: selected_mode,
                        select: Box::new(|this: &mut Self, idx, _| {
                            let mode = if idx == 0 {
                                RoutingMode::BypassRu
                            } else {
                                RoutingMode::Global
                            };
                            let st = Arc::clone(&this.state);
                            this.rt.spawn(async move {
                                let _ = st.update_settings(Some(mode), None, None, None, None).await;
                            });
                        }),
                        options: vec![
                            RadioItem {
                                label: "Smart".to_string(),
                                ..Default::default()
                            },
                            RadioItem {
                                label: "Global".to_string(),
                                ..Default::default()
                            },
                        ],
                    }
                    .into(),
                ],
                ..Default::default()
            }
            .into(),
        );

        items
    }
}

pub fn open_in_default_browser(url: &str, xdg_token: Option<&str>) -> Result<()> {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(tok) = xdg_token {
        cmd.env("XDG_ACTIVATION_TOKEN", tok);
    }
    let mut child = cmd
        .spawn()
        .context("failed to launch xdg-open (is xdg-utils installed?)")?;
    // Reap child in background so tray clicks never accumulate <defunct> zombies
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub fn spawn_tray(state: Arc<AppState>, port: u16) {
    tokio::spawn(async move {
        let initial = state.snapshot().await;
        let url = format!("http://jdeck.localhost:{port}");
        let mut tray = DeckTray {
            state: Arc::clone(&state),
            rt: TokioHandle::current(),
            url,
            status: initial.status,
            active_name: None,
            routing_mode: initial.settings.routing_mode,
        };
        tray.sync(&initial);

        // assume_sni_available(true) ensures the tray registers even when systemd --user
        // starts before plasmashell / waybar creates org.kde.StatusNotifierWatcher
        let Ok(handle) = tray.assume_sni_available(true).spawn().await else {
            state
                .push_log("warn", "tray", "System tray (StatusNotifierItem) unavailable")
                .await;
            return;
        };

        let mut rx = state.events.subscribe();
        loop {
            match rx.recv().await {
                Ok(SseMessage::State(snap)) => {
                    let snap = *snap;
                    let _ = handle.update(move |t| t.sync(&snap)).await;
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => {
                    let snap = state.snapshot().await;
                    let _ = handle.update(move |t| t.sync(&snap)).await;
                }
                Err(RecvError::Closed) => break,
            }
        }
    });
}

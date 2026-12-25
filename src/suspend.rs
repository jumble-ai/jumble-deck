use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use tokio::task::JoinHandle;
use zbus::{Connection, proxy};

use crate::model::ConnectionStatus;
use crate::xray::runner::AppState;

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait LoginManager {
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

/// Watches systemd-logind PrepareForSleep signals.
/// On resume, waits for a physical default route before reconnecting Xray (eliminates suspend/resume race).
pub fn spawn_suspend_watcher(state: Arc<AppState>) {
    tokio::spawn(async move {
        let Ok(conn) = Connection::system().await else {
            state
                .push_log(
                    "warn",
                    "suspend",
                    "D-Bus system bus unavailable; resume watcher disabled",
                )
                .await;
            return;
        };
        let Ok(proxy) = LoginManagerProxy::new(&conn).await else {
            return;
        };
        let Ok(mut stream) = proxy.receive_prepare_for_sleep().await else {
            return;
        };

        let mut was_connected_before_sleep = false;
        let mut resume_task: Option<JoinHandle<()>> = None;

        while let Some(sig) = stream.next().await {
            let Ok(args) = sig.args() else {
                continue;
            };
            if args.start {
                // Cancel any pending resume wait immediately if lid closes again mid-reconnect
                if let Some(handle) = resume_task.take() {
                    handle.abort();
                }
                let status = *state.status.read().await;
                was_connected_before_sleep = matches!(
                    status,
                    ConnectionStatus::Connected
                        | ConnectionStatus::Connecting
                        | ConnectionStatus::Reconnecting
                );
                if was_connected_before_sleep {
                    state
                        .push_log("info", "suspend", "System suspending — pausing tunnel cleanly")
                        .await;
                    state.disconnect().await;
                }
            } else if was_connected_before_sleep {
                was_connected_before_sleep = false;
                if let Some(handle) = resume_task.take() {
                    handle.abort();
                }

                let st = Arc::clone(&state);
                resume_task = Some(tokio::spawn(async move {
                    let tun_iface = st.config.read().await.settings.tun_interface.clone();
                    *st.status.write().await = ConnectionStatus::Reconnecting;
                    *st.status_message.write().await =
                        Some("System resumed — waiting for network…".to_string());
                    st.push_log(
                        "info",
                        "suspend",
                        "System resumed — waiting for default network interface…",
                    )
                    .await;
                    st.broadcast_state().await;

                    if wait_for_network(&tun_iface, Duration::from_secs(30)).await {
                        // Brief settle time for DHCP + systemd-resolved
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        st.refresh_health().await;
                        // Detach reconnect so an abort during rapid re-suspend never cancels Xray teardown mid-flight
                        let res = tokio::spawn({
                            let s = Arc::clone(&st);
                            async move { s.reconnect().await }
                        })
                        .await;
                        match res {
                            Ok(Ok(())) => {
                                st.push_log("info", "suspend", "Reconnected cleanly after resume")
                                    .await;
                            }
                            Ok(Err(e)) => {
                                st.push_log(
                                    "error",
                                    "suspend",
                                    format!("Reconnect after resume failed: {e}"),
                                )
                                .await;
                            }
                            Err(e) => {
                                st.push_log(
                                    "error",
                                    "suspend",
                                    format!("Reconnect task failed after resume: {e}"),
                                )
                                .await;
                            }
                        }
                    } else {
                        *st.status.write().await = ConnectionStatus::Error;
                        *st.status_message.write().await =
                            Some("Resume reconnect timed out waiting for network".to_string());
                        st.push_log(
                            "error",
                            "suspend",
                            "Timed out waiting for network after resume",
                        )
                        .await;
                        st.broadcast_state().await;
                    }
                }));
            }
        }
    });
}

pub async fn wait_for_network(ignore_iface: &str, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut delay = Duration::from_millis(300);
    while tokio::time::Instant::now() < deadline {
        if has_default_route(ignore_iface) {
            return true;
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(2));
    }
    false
}

fn has_default_route(ignore_iface: &str) -> bool {
    physical_default_interface(ignore_iface).is_some()
}

/// Returns the first active physical default-route interface name (excluding `lo` and `ignore_iface`).
pub fn physical_default_interface(ignore_iface: &str) -> Option<String> {
    if let Ok(table) = std::fs::read_to_string("/proc/net/route")
        && let Some(iface) = parse_ipv4_default_interface(&table, ignore_iface)
    {
        return Some(iface);
    }
    if let Ok(table) = std::fs::read_to_string("/proc/net/ipv6_route")
        && let Some(iface) = parse_ipv6_default_interface(&table, ignore_iface)
    {
        return Some(iface);
    }
    None
}

fn parse_ipv4_default_interface(table: &str, ignore_iface: &str) -> Option<String> {
    for line in table.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 8 {
            let iface = cols[0];
            let dest = cols[1];
            let flags = u32::from_str_radix(cols[3], 16).unwrap_or(0);
            // RTF_UP (0x1) covers both gatewayed Ethernet/Wi-Fi and point-to-point (PPPoE/cellular)
            if iface != ignore_iface && iface != "lo" && dest == "00000000" && (flags & 0x1) == 0x1
            {
                return Some(iface.to_string());
            }
        }
    }
    None
}

fn parse_ipv6_default_interface(table: &str, ignore_iface: &str) -> Option<String> {
    for line in table.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 10 {
            let dest = cols[0];
            let prefix = cols[1];
            let flags = u32::from_str_radix(cols[8], 16).unwrap_or(0);
            let iface = cols[9];
            if iface != ignore_iface
                && iface != "lo"
                && dest == "00000000000000000000000000000000"
                && prefix == "00"
                && (flags & 0x1) == 0x1
            {
                return Some(iface.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_gateway_and_point_to_point_ipv4_routes() {
        let ppp = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
                   jdeck0\t00000000\t00000000\t0001\t0\t0\t0\t00000000\t0\t0\t0\n\
                   ppp0\t00000000\t00000000\t0001\t0\t0\t100\t00000000\t0\t0\t0\n";
        assert_eq!(
            parse_ipv4_default_interface(ppp, "jdeck0").as_deref(),
            Some("ppp0")
        );

        let only_tun = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
                        jdeck0\t00000000\t00000000\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";
        assert!(parse_ipv4_default_interface(only_tun, "jdeck0").is_none());
    }

    #[test]
    fn detects_ipv6_default_route() {
        let v6 = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000100 00000001 00000000 00000003 eth0\n";
        assert_eq!(
            parse_ipv6_default_interface(v6, "jdeck0").as_deref(),
            Some("eth0")
        );
        assert!(parse_ipv6_default_interface(v6, "eth0").is_none());
    }
}

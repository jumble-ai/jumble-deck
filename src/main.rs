mod api;
mod model;
mod store;
mod sub;
mod suspend;
mod tray;
mod xray;

use std::net::{SocketAddr, TcpStream};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tracing_subscriber::EnvFilter;

use crate::xray::runner::AppState;

const VERSION: &str = env!("CARGO_PKG_VERSION");

enum CliAction {
    Run,
    Open,
    Help,
    Version,
}

struct CliOpts {
    action: CliAction,
    listen: SocketAddr,
    allow_remote: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let opts = parse_cli()?;
    match opts.action {
        CliAction::Help => {
            print_help();
            return Ok(());
        }
        CliAction::Version => {
            println!("jumble-deck {VERSION}");
            return Ok(());
        }
        CliAction::Open => {
            ensure_daemon_running(opts.listen);
            let url = format!("http://jdeck.localhost:{}", opts.listen.port());
            tray::open_in_default_browser(&url, None)?;
            return Ok(());
        }
        CliAction::Run => {}
    }

    if !opts.listen.ip().is_loopback() && !opts.allow_remote {
        bail!(
            "refusing to bind unauthenticated API on non-loopback address {} (pass --allow-remote to override)",
            opts.listen
        );
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cfg = store::load_or_init()?;
    let auto_connect = cfg.settings.auto_connect;
    let last_profile = cfg.last_profile_id;

    let state = AppState::new(cfg);
    state
        .push_log(
            "info",
            "deck",
            format!("JumbleDeck {VERSION} listening on http://{}", opts.listen),
        )
        .await;

    // Start background tasks
    suspend::spawn_suspend_watcher(Arc::clone(&state));
    tray::spawn_tray(Arc::clone(&state), opts.listen.port());
    tokio::spawn(Arc::clone(&state).start_traffic_loop());
    tokio::spawn(Arc::clone(&state).start_auto_refresh_loop());

    if auto_connect && let Some(pid) = last_profile {
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            let tun_iface = st.config.read().await.settings.tun_interface.clone();
            if suspend::wait_for_network(&tun_iface, Duration::from_secs(30)).await {
                st.refresh_health().await;
                if st.connect(pid).await.is_err() {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let _ = st.connect(pid).await;
                }
            } else {
                st.push_log(
                    "warn",
                    "deck",
                    "Auto-connect skipped: no default route after 30s",
                )
                .await;
            }
        });
    }

    let app = api::router(Arc::clone(&state), opts.allow_remote);
    let listener = tokio::net::TcpListener::bind(opts.listen).await?;
    tracing::info!("JumbleDeck Web UI ready at http://{}", opts.listen);

    let shutdown_state = Arc::clone(&state);
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            wait_for_shutdown_signal().await;
            tracing::info!("Shutting down JumbleDeck…");
            shutdown_state.disconnect().await;
        })
        .await?;

    Ok(())
}

fn ensure_daemon_running(listen: SocketAddr) {
    if TcpStream::connect_timeout(&listen, Duration::from_millis(200)).is_ok() {
        return;
    }
    // Only auto-start the default systemd user service when targeting its default address
    if listen != SocketAddr::from(([127, 0, 0, 1], 17890)) {
        return;
    }
    let _ = Command::new("systemctl")
        .args(["--user", "start", "jumble-deck.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    for _ in 0..25 {
        if TcpStream::connect_timeout(&listen, Duration::from_millis(100)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn print_help() {
    println!(
        "jumble-deck {VERSION} — Lightweight Xray-core daemon & embedded Web UI\n\n\
         USAGE:\n  \
           jumble-deck [OPTIONS]\n  \
           jumble-deck open [OPTIONS]\n\n\
         OPTIONS:\n  \
           --listen <ADDR>   Bind address (default: 127.0.0.1:17890, env: JUMBLE_DECK_LISTEN)\n  \
           --allow-remote    Allow binding on non-loopback interfaces (disables Host/Origin/CSRF guard)\n  \
           -V, --version     Print version and exit\n  \
           -h, --help        Print help and exit"
    );
}

fn parse_cli() -> Result<CliOpts> {
    let mut action = CliAction::Run;
    let mut listen_str = std::env::var("JUMBLE_DECK_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:17890".to_string());
    let mut allow_remote = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => action = CliAction::Help,
            "-V" | "--version" => action = CliAction::Version,
            "open" => action = CliAction::Open,
            "--allow-remote" => allow_remote = true,
            "--listen" => {
                listen_str = args
                    .next()
                    .context("--listen requires an <ip:port> argument")?;
            }
            s if s.starts_with("--listen=") => {
                listen_str = s.trim_start_matches("--listen=").to_string();
                if listen_str.is_empty() {
                    bail!("--listen= requires a non-empty <ip:port> value");
                }
            }
            other => bail!("unknown argument: {other} (try --help)"),
        }
    }

    let listen: SocketAddr = listen_str
        .parse()
        .with_context(|| format!("invalid listen address: {listen_str}"))?;

    Ok(CliOpts {
        action,
        listen,
        allow_remote,
    })
}

async fn wait_for_shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(unix)]
    let hangup = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    #[cfg(not(unix))]
    let hangup = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
        () = hangup => {},
    }
}

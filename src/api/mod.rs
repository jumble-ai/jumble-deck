use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use rust_embed::Embed;
use tokio_stream::wrappers::BroadcastStream;
use uuid::Uuid;

use crate::model::{
    AddSubscriptionReq, ApiError, AppSnapshot, LogEntry, SseMessage, SubscriptionView,
    UpdateSettingsReq, UpdateSubscriptionReq,
};
use crate::xray::runner::AppState;

#[derive(Embed)]
#[folder = "web/dist"]
struct WebAssets;

const CSP_POLICY: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'";

pub fn router(state: Arc<AppState>, allow_remote: bool) -> Router {
    let app = Router::new()
        .route("/api/state", get(get_state))
        .route("/api/events", get(sse_events))
        .route("/api/connect/{id}", post(connect_profile))
        .route("/api/disconnect", post(disconnect))
        .route("/api/reconnect", post(reconnect))
        .route("/api/subscriptions", post(add_subscription))
        .route("/api/subscriptions/{id}/refresh", post(refresh_subscription))
        .route(
            "/api/subscriptions/{id}",
            patch(update_subscription).delete(delete_subscription),
        )
        .route("/api/ping/{id}", post(ping_profile))
        .route("/api/ping-all", post(ping_all))
        .route("/api/settings", patch(update_settings))
        .route("/api/logs", get(get_logs).delete(clear_logs))
        .route("/api/config/active", get(get_active_config))
        .fallback(serve_static)
        .with_state(state);

    if allow_remote {
        app
    } else {
        app.layer(middleware::from_fn(local_origin_guard))
    }
}

/// Blocks DNS rebinding, cross-origin reads, and cross-site CSRF against the local control plane.
async fn local_origin_guard(req: Request, next: Next) -> Response {
    if let Some(host) = req.headers().get(header::HOST).and_then(|v| v.to_str().ok())
        && !is_allowed_local_host(host)
    {
        return api_err(StatusCode::FORBIDDEN, "forbidden Host header").into_response();
    }

    if let Some(origin) = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        && !is_allowed_local_origin(origin)
    {
        return api_err(StatusCode::FORBIDDEN, "forbidden Origin header").into_response();
    }

    if req.uri().path().starts_with("/api/")
        && let Some(site) = req
            .headers()
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
        && site.eq_ignore_ascii_case("cross-site")
    {
        return api_err(StatusCode::FORBIDDEN, "cross-site API request blocked").into_response();
    }

    next.run(req).await
}

fn is_allowed_local_host(host_header: &str) -> bool {
    let trimmed = host_header.trim();
    let host = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        trimmed.split(':').next().unwrap_or("")
    };
    is_loopback_hostname(host)
}

fn is_allowed_local_origin(origin: &str) -> bool {
    let Ok(parsed) = url::Url::parse(origin) else {
        return false;
    };
    if parsed.scheme() != "http" {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    is_loopback_hostname(host.trim_matches(['[', ']']))
}

fn is_loopback_hostname(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "jdeck.localhost" | "::1"
    )
}

fn api_err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<ApiError>) {
    (status, Json(ApiError { error: msg.into() }))
}

async fn get_state(State(state): State<Arc<AppState>>) -> Json<AppSnapshot> {
    Json(state.snapshot().await)
}

async fn sse_events(
    State(state): State<Arc<AppState>>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let initial = SseMessage::State(Box::new(state.snapshot().await));
    let rx = state.events.subscribe();

    let init_stream = futures_util::stream::once(async move {
        let json = serde_json::to_string(&initial).unwrap_or_default();
        Ok::<Event, Infallible>(Event::default().data(json))
    });

    let live_stream = BroadcastStream::new(rx).filter_map(|msg| async move {
        match msg {
            Ok(ev) => {
                let json = serde_json::to_string(&ev).ok()?;
                Some(Ok::<Event, Infallible>(Event::default().data(json)))
            }
            Err(_) => None,
        }
    });

    Sse::new(init_stream.chain(live_stream)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    )
}

async fn connect_profile(
    State(state): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
) -> Result<Json<AppSnapshot>, (StatusCode, Json<ApiError>)> {
    // Detach lifecycle transition so HTTP client disconnects cannot cancel Xray teardown mid-flight
    let st = Arc::clone(&state);
    tokio::spawn(async move { st.connect(id).await })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(state.snapshot().await))
}

async fn disconnect(State(state): State<Arc<AppState>>) -> Json<AppSnapshot> {
    let st = Arc::clone(&state);
    let _ = tokio::spawn(async move { st.disconnect().await }).await;
    Json(state.snapshot().await)
}

async fn reconnect(
    State(state): State<Arc<AppState>>,
) -> Result<Json<AppSnapshot>, (StatusCode, Json<ApiError>)> {
    let st = Arc::clone(&state);
    tokio::spawn(async move { st.reconnect().await })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(state.snapshot().await))
}

async fn add_subscription(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AddSubscriptionReq>,
) -> Result<Json<SubscriptionView>, (StatusCode, Json<ApiError>)> {
    let sub = state
        .add_subscription(req.input, req.name, req.send_hwid, req.user_agent)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(sub))
}

async fn refresh_subscription(
    State(state): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    let st = Arc::clone(&state);
    let count = tokio::spawn(async move { st.refresh_subscription(id).await })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({ "imported": count })))
}

async fn update_subscription(
    State(state): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateSubscriptionReq>,
) -> Result<Json<SubscriptionView>, (StatusCode, Json<ApiError>)> {
    let sub = state
        .update_subscription(id, req.name, req.send_hwid, req.user_agent)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(sub))
}

async fn delete_subscription(
    State(state): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, (StatusCode, Json<ApiError>)> {
    let st = Arc::clone(&state);
    tokio::spawn(async move { st.delete_subscription(id).await })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn ping_profile(
    State(state): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
) -> Json<serde_json::Value> {
    let ms = state.ping_profile(id).await;
    Json(serde_json::json!({ "profile_id": id, "ms": ms }))
}

async fn ping_all(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let ids: Vec<Uuid> = state
        .config
        .read()
        .await
        .profiles
        .iter()
        .map(|p| p.id)
        .collect();
    let count = ids.len();
    for id in ids {
        let st = Arc::clone(&state);
        tokio::spawn(async move {
            let _ = st.ping_profile(id).await;
        });
    }
    Json(serde_json::json!({ "started": count }))
}

async fn update_settings(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UpdateSettingsReq>,
) -> Result<Json<AppSnapshot>, (StatusCode, Json<ApiError>)> {
    let st = Arc::clone(&state);
    tokio::spawn(async move {
        st.update_settings(
            req.routing_mode,
            req.tun_enabled,
            req.auto_connect,
            req.socks_port,
            req.http_port,
        )
        .await
    })
    .await
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(state.snapshot().await))
}

async fn get_logs(State(state): State<Arc<AppState>>) -> Json<Vec<LogEntry>> {
    let logs = state.logs.read().await.iter().cloned().collect();
    Json(logs)
}

async fn clear_logs(State(state): State<Arc<AppState>>) -> StatusCode {
    state.logs.write().await.clear();
    StatusCode::NO_CONTENT
}

async fn get_active_config(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<ApiError>)> {
    state
        .active_config_redacted()
        .await
        .map(Json)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "no active tunnel"))
}

async fn serve_static(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let file_path = if path.is_empty() { "index.html" } else { path };

    if let Some(asset) = WebAssets::get(file_path) {
        let content_type = if file_path.ends_with(".html") {
            "text/html; charset=utf-8".to_string()
        } else {
            mime_guess::from_path(file_path)
                .first_or_octet_stream()
                .as_ref()
                .to_string()
        };
        return (
            [
                (header::CONTENT_TYPE, content_type),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                (header::REFERRER_POLICY, "no-referrer".to_string()),
                (header::CONTENT_SECURITY_POLICY, CSP_POLICY.to_string()),
            ],
            asset.data.into_owned(),
        )
            .into_response();
    }

    // SPA fallback to index.html for client-side routes
    if let Some(index) = WebAssets::get("index.html") {
        return (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                (header::REFERRER_POLICY, "no-referrer".to_string()),
                (header::CONTENT_SECURITY_POLICY, CSP_POLICY.to_string()),
            ],
            index.data.into_owned(),
        )
            .into_response();
    }

    (StatusCode::NOT_FOUND, "Web UI not built").into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppConfig, Subscription};

    fn test_app() -> Router {
        let mut cfg = AppConfig::new("jd-secret-hwid-12345".into());
        cfg.subscriptions.push(Subscription {
            id: Uuid::new_v4(),
            name: "Demo".into(),
            url: "https://panel.example.com/sub/super-secret-token-xyz".into(),
            send_hwid: true,
            user_agent: "Happ/JDeck/0.1.0".into(),
            format: "xray_json".into(),
            last_updated: None,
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
        });
        router(AppState::new(cfg), false)
    }

    #[test]
    fn host_and_origin_validation_rules() {
        assert!(is_allowed_local_host("127.0.0.1:17890"));
        assert!(is_allowed_local_host("jdeck.localhost:17890"));
        assert!(is_allowed_local_host("localhost:17890"));
        assert!(is_allowed_local_host("[::1]:17890"));
        assert!(!is_allowed_local_host("rebind.evil.example:17890"));
        assert!(!is_allowed_local_host("127.0.0.1.evil.example"));

        assert!(is_allowed_local_origin("http://jdeck.localhost:17890"));
        assert!(is_allowed_local_origin("http://127.0.0.1:5173"));
        assert!(!is_allowed_local_origin("https://evil.example"));
        assert!(!is_allowed_local_origin("http://evil.example:17890"));
    }

    #[tokio::test]
    async fn api_blocks_cross_origin_and_redacts_secrets() {
        let app = test_app();
        // Verify Host/Origin/Sec-Fetch-Site checks on live loopback listener
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let base = format!("http://{addr}");

        // 1. Valid local request succeeds and omits subscription token URL and hwid
        let ok = client.get(format!("{base}/api/state")).send().await.unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let body = ok.text().await.unwrap();
        assert!(!body.contains("super-secret-token-xyz"));
        assert!(!body.contains("jd-secret-hwid-12345"));
        assert!(body.contains("\"has_url\":true"));

        // 2. DNS rebinding Host header is rejected
        let bad_host = client
            .get(format!("{base}/api/state"))
            .header("Host", "rebind.evil.example:17890")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_host.status(), StatusCode::FORBIDDEN);

        // 3. Cross-origin Origin header is rejected
        let bad_origin = client
            .get(format!("{base}/api/state"))
            .header("Origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

        // 4. Cross-site CSRF POST is rejected
        let csrf = client
            .post(format!("{base}/api/disconnect"))
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .await
            .unwrap();
        assert_eq!(csrf.status(), StatusCode::FORBIDDEN);

        // 5. Origin: null is rejected
        let null_origin = client
            .get(format!("{base}/api/state"))
            .header("Origin", "null")
            .send()
            .await
            .unwrap();
        assert_eq!(null_origin.status(), StatusCode::FORBIDDEN);

        server.abort();
    }
}

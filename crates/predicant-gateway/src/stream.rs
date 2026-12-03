//! `/v1/stream`: a WebSocket that relays the indexer's updates. Connections
//! are capped in all and per client, and a closed socket is noticed at once.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use tokio::sync::broadcast;

use crate::limits::Client;
use crate::state::Shared;

/// Largest message a client may send (clients have nothing to say; this only bounds reads).
const MAX_INBOUND: usize = 4 * 1024;

pub async fn stream(State(st): State<Shared>, client: Client, ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>) -> Response {
    // The slot is taken before the upgrade and held for the life of the connection.
    let slot = match st.limits.ws.acquire(client) {
        Ok(s) => s,
        Err(refused) => return refused,
    };
    let ws = match ws {
        Ok(ws) => ws,
        Err(e) => return e.into_response(),
    };
    let rx = st.stream.subscribe();
    ws.max_message_size(MAX_INBOUND).max_frame_size(MAX_INBOUND).on_upgrade(move |socket| async move {
        let _slot = slot;
        relay(socket, rx).await;
    })
}

async fn relay(mut socket: WebSocket, mut rx: broadcast::Receiver<String>) {
    let hello = serde_json::json!({"type": "hello", "program_id": predicant_sdk::PROGRAM_ID.to_string()}).to_string();
    if socket.send(Message::Text(hello.into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Ok(msg) => {
                    if socket.send(Message::Text(msg.into())).await.is_err() {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return,
            },
            // Reading answers pings and notices a close or a dropped connection.
            inbound = socket.recv() => match inbound {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                Some(Ok(_)) => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::{Request, StatusCode};
    use axum::routing::get;
    use axum::Router;
    use std::net::SocketAddr;
    use tower::ServiceExt;

    #[tokio::test]
    async fn refuses_a_stream_connection_past_the_per_client_cap() {
        let st = AppState::for_tests();
        let app = Router::new()
            .route("/v1/stream", get(stream))
            .layer(axum::middleware::from_fn_with_state(st.clone(), crate::limits::admit))
            .with_state(st.clone());
        let req = || {
            let mut r = Request::builder()
                .uri("/v1/stream")
                .header("connection", "upgrade")
                .header("upgrade", "websocket")
                .header("sec-websocket-version", "13")
                .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==") // RFC 6455 sample key. gitleaks:allow
                .body(Body::empty())
                .unwrap();
            r.extensions_mut().insert(ConnectInfo("203.0.113.5:1".parse::<SocketAddr>().unwrap()));
            r
        };
        // Hold every slot this client may have.
        let held: Vec<_> = (0..crate::limits::WS_PER_CLIENT).map(|_| st.limits.ws.acquire(crate::limits::Client::at("203.0.113.5")).unwrap()).collect();
        let resp = app.clone().oneshot(req()).await.unwrap();
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(resp.headers().contains_key("retry-after"));
        drop(held);
        // With a slot free the request gets past the cap (a test request can't actually upgrade).
        let resp = app.oneshot(req()).await.unwrap();
        assert_ne!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(st.limits.ws.open(), 0, "a refused upgrade gives its slot back");
    }
}

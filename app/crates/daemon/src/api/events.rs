use crate::state::{now_ms, AppState};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use serde_json::json;

pub async fn ws(State(st): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| handle(socket, st))
}

async fn handle(mut socket: WebSocket, st: AppState) {
    let mut rx = st.events.subscribe();

    let hello = json!({
        "type": "hello",
        "serverTime": now_ms(),
        "kernel": { "version": st.kernel_version() },
    });
    if socket
        .send(Message::Text(hello.to_string().into()))
        .await
        .is_err()
    {
        return;
    }

    loop {
        tokio::select! {
            message = rx.recv() => match message {
                Ok(text) => {
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    let note = json!({ "type": "warn", "message": format!("事件积压，丢弃 {skipped} 条") });
                    let _ = socket.send(Message::Text(note.to_string().into())).await;
                }
                Err(_) => break,
            },
            incoming = socket.recv() => match incoming {
                None => break,
                Some(Ok(Message::Close(_))) => break,
                Some(Ok(_)) => {}
                Some(Err(_)) => break,
            },
        }
    }
}

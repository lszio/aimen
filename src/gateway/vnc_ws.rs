use axum::extract::ws::{Message, WebSocket};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Built-in Rust VNC-over-WebSocket bridge (replaces external Python `websockify`).
/// Relays raw RFB TCP bytes to/from WebSocket binary frames.
pub async fn bridge_vnc_websocket(socket: WebSocket, target_host: String, target_port: u16) {
    let addr = format!("{target_host}:{target_port}");
    let stream = match TcpStream::connect(&addr).await {
        Ok(s) => s,
        Err(err) => {
            let (mut ws_tx, _) = socket.split();
            let _ = ws_tx
                .send(Message::Text(
                    format!("VNC upstream `{addr}` unavailable: {err}").into(),
                ))
                .await;
            return;
        }
    };

    let _ = stream.set_nodelay(true);
    let (mut tcp_rd, mut tcp_wr) = stream.into_split();
    let (mut ws_tx, mut ws_rx) = socket.split();

    let tcp_to_ws = tokio::spawn(async move {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match tcp_rd.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if ws_tx
                        .send(Message::Binary(Bytes::copy_from_slice(&buf[..n])))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });

    let ws_to_tcp = tokio::spawn(async move {
        while let Some(Ok(msg)) = ws_rx.next().await {
            match msg {
                Message::Binary(data) => {
                    if tcp_wr.write_all(&data).await.is_err() {
                        break;
                    }
                }
                Message::Text(text) => {
                    if tcp_wr.write_all(text.as_bytes()).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    });

    let _ = tokio::select! {
        _ = tcp_to_ws => {},
        _ = ws_to_tcp => {},
    };
}

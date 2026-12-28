use axum::body::Body;
use axum::extract::ws::{Message, WebSocket};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, Response, StatusCode};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message as TungMsg;

const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailers",
    "transfer-encoding",
    "upgrade",
    "host",
];

fn is_hop_by_hop(name: &str) -> bool {
    HOP_BY_HOP.iter().any(|h| h.eq_ignore_ascii_case(name))
}

/// Zero-buffer streaming HTTP reverse proxy (supports SSE token streams, logs, and large bodies).
pub async fn proxy_http(
    client: &reqwest::Client,
    upstream_base: &str,
    subpath: &str,
    req: Request<Body>,
) -> Response<Body> {
    let base = upstream_base.trim_end_matches('/');
    let clean_sub = subpath.trim_start_matches('/');
    let query = req
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let target_url = if clean_sub.is_empty() {
        format!("{base}/{query}")
    } else {
        format!("{base}/{clean_sub}{query}")
    };

    let method = match reqwest::Method::from_bytes(req.method().as_str().as_bytes()) {
        Ok(m) => m,
        Err(_) => {
            return Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(Body::from("invalid HTTP method"))
                .unwrap();
        }
    };

    let mut builder = client.request(method, &target_url);
    for (name, value) in req.headers() {
        if !is_hop_by_hop(name.as_str()) {
            if let Ok(v) = reqwest::header::HeaderValue::from_bytes(value.as_bytes()) {
                if let Ok(n) = reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()) {
                    builder = builder.header(n, v);
                }
            }
        }
    }

    // Stream request body without buffering the entire payload in memory
    let req_stream = req.into_body().into_data_stream();
    builder = builder.body(reqwest::Body::wrap_stream(req_stream));

    match builder.send().await {
        Ok(upstream_resp) => {
            let status = StatusCode::from_u16(upstream_resp.status().as_u16())
                .unwrap_or(StatusCode::BAD_GATEWAY);
            let mut resp_headers = HeaderMap::new();
            for (name, value) in upstream_resp.headers() {
                if is_hop_by_hop(name.as_str())
                    || name.as_str().eq_ignore_ascii_case("x-frame-options")
                    || name
                        .as_str()
                        .eq_ignore_ascii_case("content-security-policy")
                {
                    continue;
                }
                if let (Ok(n), Ok(v)) = (
                    HeaderName::from_bytes(name.as_str().as_bytes()),
                    HeaderValue::from_bytes(value.as_bytes()),
                ) {
                    resp_headers.insert(n, v);
                }
            }
            // Stream response chunks directly to client (zero-buffer SSE & large download support)
            let stream = upstream_resp.bytes_stream();
            let mut resp = Response::builder()
                .status(status)
                .body(Body::from_stream(stream))
                .unwrap();
            *resp.headers_mut() = resp_headers;
            resp
        }
        Err(err) => Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::from(format!(
                "upstream `{target_url}` unreachable: {err}"
            )))
            .unwrap(),
    }
}

/// Bidirectional WebSocket proxy from browser client to an upstream ws:// service.
pub async fn proxy_ws(client_ws: WebSocket, upstream_ws_url: String) {
    let (upstream_ws, _) = match tokio_tungstenite::connect_async(&upstream_ws_url).await {
        Ok(conn) => conn,
        Err(err) => {
            let (mut tx, _) = client_ws.split();
            let _ = tx
                .send(Message::Text(
                    format!("upstream ws connect failed ({upstream_ws_url}): {err}").into(),
                ))
                .await;
            return;
        }
    };

    let (mut c_tx, mut c_rx) = client_ws.split();
    let (mut u_tx, mut u_rx) = upstream_ws.split();

    let c2u = tokio::spawn(async move {
        while let Some(Ok(msg)) = c_rx.next().await {
            let mapped = match msg {
                Message::Text(t) => TungMsg::Text(t.as_str().into()),
                Message::Binary(b) => TungMsg::Binary(b),
                Message::Ping(p) => TungMsg::Ping(p),
                Message::Pong(p) => TungMsg::Pong(p),
                Message::Close(_) => {
                    let _ = u_tx.send(TungMsg::Close(None)).await;
                    break;
                }
            };
            if u_tx.send(mapped).await.is_err() {
                break;
            }
        }
    });

    let u2c = tokio::spawn(async move {
        while let Some(Ok(msg)) = u_rx.next().await {
            let mapped = match msg {
                TungMsg::Text(t) => Message::Text(t.as_str().into()),
                TungMsg::Binary(b) => Message::Binary(b),
                TungMsg::Ping(p) => Message::Ping(p),
                TungMsg::Pong(p) => Message::Pong(p),
                TungMsg::Close(_) => {
                    let _ = c_tx.send(Message::Close(None)).await;
                    break;
                }
                TungMsg::Frame(_) => continue,
            };
            if c_tx.send(mapped).await.is_err() {
                break;
            }
        }
    });

    let _ = tokio::select! {
        _ = c2u => {},
        _ = u2c => {},
    };
}

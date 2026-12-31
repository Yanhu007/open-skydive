//! Streamable HTTP MCP router (`POST /mcp`) for attaching external hosts to a local daemon.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::Event;
use axum::response::{IntoResponse, Response, Sse};
use axum::routing::post;
use axum::{Json, Router};
use futures_util::stream;
use tokio::sync::mpsc;

use crate::server::{JsonRpcRequest, McpBackend, McpDispatcher};

/// Builds an Axum router exposing `POST /mcp` backed by `dispatcher`.
pub fn build_mcp_http_router<B: McpBackend + 'static>(dispatcher: Arc<McpDispatcher<B>>) -> Router {
    Router::new()
        .route("/mcp", post(handle_mcp_post::<B>))
        .with_state(dispatcher)
}

async fn handle_mcp_post<B: McpBackend + 'static>(
    State(dispatcher): State<Arc<McpDispatcher<B>>>,
    headers: HeaderMap,
    Json(req): Json<JsonRpcRequest>,
) -> Response {
    // A synchronous backend may own a long-lived executor and call Handle::block_on.
    // Keep the HTTP runtime available to deliver concurrent controls.
    if req.is_computer_task()
        && headers
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|accept| accept.split(',').any(|v| v.trim() == "text/event-stream"))
    {
        let (tx, rx) = mpsc::channel(2);
        tokio::task::spawn_blocking(move || {
            let publish = |value| {
                let event = Event::default().json_data(value);
                if tx.try_send(event).is_err() {
                    tracing::debug!("MCP task event stream disconnected");
                }
            };
            if let Some(resp) = dispatcher.handle_with_progress(req, &publish) {
                publish(serde_json::json!(resp));
            }
        });
        return Sse::new(stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        }))
        .into_response();
    }
    match tokio::task::spawn_blocking(move || dispatcher.handle(req)).await {
        Ok(Some(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(err) => {
            tracing::error!(%err, "MCP request worker failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

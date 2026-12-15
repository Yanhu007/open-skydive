//! Streamable HTTP MCP router (`POST /mcp`) for attaching external hosts to a local daemon.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};

use crate::server::{JsonRpcRequest, McpBackend, McpDispatcher};

/// Builds an Axum router exposing `POST /mcp` backed by `dispatcher`.
pub fn build_mcp_http_router<B: McpBackend + 'static>(dispatcher: Arc<McpDispatcher<B>>) -> Router {
    Router::new()
        .route("/mcp", post(handle_mcp_post::<B>))
        .with_state(dispatcher)
}

async fn handle_mcp_post<B: McpBackend + 'static>(
    State(dispatcher): State<Arc<McpDispatcher<B>>>,
    Json(req): Json<JsonRpcRequest>,
) -> impl IntoResponse {
    match dispatcher.handle(req) {
        Some(resp) => (StatusCode::OK, Json(resp)).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

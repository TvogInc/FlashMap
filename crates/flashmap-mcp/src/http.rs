use crate::{McpServer, ipc};
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::sse::{Event, Sse},
    routing::{get, post},
};
use futures_util::stream;
use serde_json::Value;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

pub async fn serve_http(server: McpServer, port: u16) -> Result<(), anyhow::Error> {
    let app = Router::new()
        .route("/mcp", post(handle_post).get(handle_sse))
        .route("/telemetry", get(handle_telemetry))
        .with_state(Arc::new(server));

    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(address).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

async fn handle_telemetry(State(server): State<Arc<McpServer>>) -> Json<ipc::TelemetrySnapshot> {
    Json(server.telemetry_handle().snapshot())
}

async fn handle_post(
    State(server): State<Arc<McpServer>>,
    Json(request): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    match server.handle(&request) {
        Some(response) => Ok(Json(response)),
        None => Ok(Json(serde_json::json!({"jsonrpc":"2.0","result":{}}))),
    }
}

async fn handle_sse(
    State(_server): State<Arc<McpServer>>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let event = Event::default().event("endpoint").data("/mcp");
    Sse::new(stream::once(async move { Ok::<Event, Infallible>(event) }))
}

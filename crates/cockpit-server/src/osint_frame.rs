//! `/api/osint/frame` — the OSINT graph seen from one place in it, for `/osint-frame`.
//!
//! The same bytes as `/osint.soa`, walked by the `osint-frame` crate. Nothing of the graph goes to the browser but what
//! is in view.

use std::sync::LazyLock;

use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, http::header};
use osint_frame::Graph;
use serde::Deserialize;

static GRAPH: LazyLock<Option<Graph>> = LazyLock::new(|| {
    Graph::read(crate::OSINT_SOA.as_slice())
        .inspect_err(|e| tracing::error!("osint-frame: the baked graph cannot be read: {e}"))
        .ok()
});

#[derive(Debug, Deserialize)]
pub struct Asks {
    /// The address of an entity. Without it the frame is that of the one with the most ties.
    at: Option<u16>,
    /// Instead: part of a name. Answers with a list of places.
    find: Option<String>,
}

/// `GET /api/osint/frame[?at=<address>|?find=<part of a name>]`
pub async fn osint_frame_handler(Query(asks): Query<Asks>) -> Response {
    let Some(graph) = GRAPH.as_ref() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // The addresses are those of this bake, so an answer is not to outlive it.
    let fresh = [(header::CACHE_CONTROL, "no-cache")];
    if let Some(text) = asks.find {
        return (fresh, Json(graph.finds(&text))).into_response();
    }
    match asks
        .at
        .or_else(|| graph.begins())
        .and_then(|at| graph.frame(at))
    {
        Some(frame) => (fresh, Json(frame)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

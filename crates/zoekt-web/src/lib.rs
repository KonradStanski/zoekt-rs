use std::sync::Arc;

use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Query as QueryExtractor, State},
    response::IntoResponse,
    routing::get,
};
use serde::{Deserialize, Serialize};
use zoekt_core::{SearchOptions, SearchResult};
use zoekt_query::parse;
use zoekt_search::Searcher;

pub struct AppState<S: ?Sized> {
    pub searcher: Arc<S>,
}

impl<S: ?Sized> Clone for AppState<S> {
    fn clone(&self) -> Self {
        Self {
            searcher: Arc::clone(&self.searcher),
        }
    }
}

pub fn router<S>(searcher: Arc<S>) -> Router
where
    S: Searcher + ?Sized + 'static,
{
    Router::new()
        .route("/healthz", get(healthz::<S>))
        .route("/api/search", get(search::<S>))
        .with_state(AppState { searcher })
}

#[derive(Debug, Deserialize)]
pub struct SearchRequest {
    pub q: String,
    pub num: Option<usize>,
    pub context: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub ok: bool,
}

async fn healthz<S>() -> impl IntoResponse
where
    S: Searcher + ?Sized + 'static,
{
    Json(HealthResponse { ok: true })
}

async fn search<S>(
    State(state): State<AppState<S>>,
    QueryExtractor(request): QueryExtractor<SearchRequest>,
) -> Result<Json<SearchResult>, (axum::http::StatusCode, String)>
where
    S: Searcher + ?Sized + 'static,
{
    let query =
        parse(&request.q).map_err(|err| (axum::http::StatusCode::BAD_REQUEST, err.to_string()))?;
    let options = SearchOptions {
        max_doc_display_count: request.num.unwrap_or(50),
        context_lines: request.context.unwrap_or(0),
        ..SearchOptions::default()
    };
    let result = state.searcher.search(&query, &options).map_err(|err| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            err.to_string(),
        )
    })?;
    Ok(Json(result))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberedLine {
    pub line_num: usize,
    pub content: String,
}

pub fn add_line_numbers(content: &str, line_num: usize, is_before: bool) -> Vec<NumberedLine> {
    if content.is_empty() {
        return Vec::new();
    }
    let lines = content.lines().collect::<Vec<_>>();
    let len = lines.len();
    lines
        .iter()
        .enumerate()
        .map(|(idx, line)| NumberedLine {
            line_num: if is_before {
                line_num - len + idx
            } else {
                line_num + idx + 1
            },
            content: (*line).to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use serde_json::Value;
    use tower::util::ServiceExt;
    use zoekt_core::Repository;
    use zoekt_index::{Document, InMemoryIndex};
    use zoekt_search::ShardedSearcher;

    use super::{add_line_numbers, router};

    #[test]
    fn numbers_before_lines() {
        let lines = add_line_numbers("alpha\nbeta\n", 10, true);
        assert_eq!(lines[0].line_num, 8);
        assert_eq!(lines[1].line_num, 9);
    }

    #[tokio::test]
    async fn search_route_returns_json_results() {
        let searcher = Arc::new(ShardedSearcher::new(vec![Arc::new(InMemoryIndex::build(
            Repository {
                name: "repo".to_string(),
                ..Repository::default()
            },
            vec![Document::new("src/lib.rs", "pub fn alpha() {}")],
        ))]));
        let app = router(searcher);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/search?q=alpha")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["files"].as_array().unwrap().len(), 1);
        assert_eq!(json["files"][0]["file_name"], "src/lib.rs");
    }

    #[tokio::test]
    async fn health_route_reports_ok() {
        let searcher = Arc::new(ShardedSearcher::new(vec![Arc::new(InMemoryIndex::build(
            Repository {
                name: "repo".to_string(),
                ..Repository::default()
            },
            vec![Document::new("src/lib.rs", "pub fn alpha() {}")],
        ))]));
        let app = router(searcher);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["ok"], true);
    }
}

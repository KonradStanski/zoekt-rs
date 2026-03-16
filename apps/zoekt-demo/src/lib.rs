use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use axum::{
    Router,
    extract::{Query as QueryExtractor, State},
    response::Html,
    routing::get,
};
use serde::Deserialize;
use tempfile::TempDir;
use zoekt_core::SearchOptions;
use zoekt_git::index_git_worktree;
use zoekt_index::{SHARD_FILE_EXTENSION, index_directory, shard_file_name};
use zoekt_query::parse;
use zoekt_search::{DirectorySearcher, Searcher};
use zoekt_web_ui::render_search_page;

pub struct IndexedDemo {
    pub repository_name: String,
    pub shard_dir: PathBuf,
    pub shard_path: PathBuf,
    tempdir: Option<TempDir>,
}

impl IndexedDemo {
    pub fn open_searcher(&self) -> Result<DirectorySearcher> {
        DirectorySearcher::open(&self.shard_dir)
    }

    pub fn is_temporary(&self) -> bool {
        self.tempdir.is_some()
    }
}

pub fn index_path_for_demo(
    path: impl AsRef<Path>,
    output_dir: Option<PathBuf>,
) -> Result<IndexedDemo> {
    let path = path.as_ref();
    let repository_name = repository_name_for_path(path);
    let path_root = fs::canonicalize(path)?;
    let (shard_dir, tempdir) = match output_dir {
        Some(output_dir) => {
            fs::create_dir_all(&output_dir)?;
            (output_dir, None)
        }
        None => {
            let tempdir = TempDir::new()?;
            (tempdir.path().to_path_buf(), Some(tempdir))
        }
    };

    let excluded_prefix = shard_prefix_within_root(&path_root, &shard_dir)?;
    let index = index_git_worktree(path).or_else(|_| index_directory(&repository_name, path))?;
    let index = strip_output_directory(index, excluded_prefix.as_deref());
    let shard_path = shard_dir.join(shard_file_name(&repository_name));
    index.write_to_path(&shard_path)?;

    Ok(IndexedDemo {
        repository_name,
        shard_dir,
        shard_path,
        tempdir,
    })
}

pub fn repository_name_for_path(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "repository".to_string())
}

pub fn has_shard_files(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }

    fs::read_dir(path)
        .into_iter()
        .flat_map(|entries| entries.flatten())
        .any(|entry| {
            entry
                .path()
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext == SHARD_FILE_EXTENSION)
                .unwrap_or(false)
        })
}

fn strip_output_directory(
    index: zoekt_index::InMemoryIndex,
    excluded_prefix: Option<&str>,
) -> zoekt_index::InMemoryIndex {
    let Some(excluded_prefix) = excluded_prefix else {
        return index;
    };

    let (repository, documents) = index.into_parts();
    let excluded_prefix = excluded_prefix.trim_end_matches('/');
    let documents = documents
        .into_iter()
        .filter(|document| {
            document.path != excluded_prefix
                && !document.path.starts_with(&format!("{excluded_prefix}/"))
        })
        .collect();
    zoekt_index::InMemoryIndex::build(repository, documents)
}

fn shard_prefix_within_root(root: &Path, shard_dir: &Path) -> Result<Option<String>> {
    let shard_dir = if shard_dir.is_absolute() {
        shard_dir.to_path_buf()
    } else {
        std::env::current_dir()?.join(shard_dir)
    };
    let shard_dir = fs::canonicalize(&shard_dir)?;
    if !shard_dir.starts_with(root) {
        return Ok(None);
    }

    let relative = shard_dir
        .strip_prefix(root)
        .ok()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .filter(|path| !path.is_empty());
    Ok(relative)
}

pub fn router<S>(searcher: Arc<S>) -> Router
where
    S: Searcher + ?Sized + 'static,
{
    let api_searcher = Arc::clone(&searcher);
    Router::new()
        .route("/", get(search_page::<S>))
        .with_state(UiState { searcher })
        .merge(zoekt_web::router(api_searcher))
}

#[derive(Debug, Deserialize)]
pub struct UiSearchRequest {
    pub q: Option<String>,
    pub num: Option<usize>,
    pub context: Option<usize>,
}

pub struct UiState<S: ?Sized> {
    pub searcher: Arc<S>,
}

impl<S: ?Sized> Clone for UiState<S> {
    fn clone(&self) -> Self {
        Self {
            searcher: Arc::clone(&self.searcher),
        }
    }
}

async fn search_page<S>(
    State(state): State<UiState<S>>,
    QueryExtractor(request): QueryExtractor<UiSearchRequest>,
) -> Result<Html<String>, (axum::http::StatusCode, String)>
where
    S: Searcher + ?Sized + 'static,
{
    let query_text = request.q.unwrap_or_default();
    let result = if query_text.trim().is_empty() {
        None
    } else {
        let query = parse(&query_text)
            .map_err(|err| (axum::http::StatusCode::BAD_REQUEST, err.to_string()))?;
        let options = SearchOptions {
            max_doc_display_count: request.num.unwrap_or(50),
            context_lines: request.context.unwrap_or(0),
            ..SearchOptions::default()
        };
        Some(state.searcher.search(&query, &options).map_err(|err| {
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                err.to_string(),
            )
        })?)
    };

    Ok(Html(render_search_page(&query_text, result.as_ref())))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use serde_json::Value;
    use tempfile::tempdir;
    use tower::util::ServiceExt;
    use zoekt_core::{Repository, SearchOptions};
    use zoekt_index::{Document, InMemoryIndex};
    use zoekt_query::parse;
    use zoekt_search::{Searcher, ShardedSearcher};

    use super::{has_shard_files, index_path_for_demo, repository_name_for_path, router};

    #[test]
    fn repository_name_uses_last_path_segment() {
        assert_eq!(
            repository_name_for_path(std::path::Path::new("/tmp/demo-repo")),
            "demo-repo"
        );
    }

    #[test]
    fn demo_index_writes_searchable_shards_for_plain_directories() {
        let tempdir = tempdir().unwrap();
        let repo_dir = tempdir.path().join("demo-repo");
        std::fs::create_dir_all(repo_dir.join("src")).unwrap();
        std::fs::write(repo_dir.join("src/lib.rs"), "pub fn alpha() {}").unwrap();
        let shard_dir = tempdir.path().join("shards");

        let indexed = index_path_for_demo(&repo_dir, Some(shard_dir.clone())).unwrap();
        assert_eq!(indexed.repository_name, "demo-repo");
        assert!(!indexed.is_temporary());
        assert!(has_shard_files(&shard_dir));

        let searcher = indexed.open_searcher().unwrap();
        let result = searcher
            .search(&parse("alpha").unwrap(), &SearchOptions::default())
            .unwrap();
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].file_name, "src/lib.rs");
    }

    #[test]
    fn demo_index_excludes_output_directory_from_results() {
        let tempdir = tempdir().unwrap();
        let repo_dir = tempdir.path().join("demo-repo");
        let shard_dir = repo_dir.join(".zoekt-demo");
        std::fs::create_dir_all(repo_dir.join("src")).unwrap();
        std::fs::create_dir_all(&shard_dir).unwrap();
        std::fs::write(repo_dir.join("src/lib.rs"), "pub fn alpha() {}").unwrap();
        std::fs::write(shard_dir.join("stale.txt"), "stale token").unwrap();

        let indexed = index_path_for_demo(&repo_dir, Some(shard_dir.clone())).unwrap();
        let searcher = indexed.open_searcher().unwrap();
        let result = searcher
            .search(&parse("stale").unwrap(), &SearchOptions::default())
            .unwrap();

        assert!(has_shard_files(&shard_dir));
        assert!(result.files.is_empty());
    }

    #[tokio::test]
    async fn demo_root_route_renders_html_results() {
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
                    .uri("/?q=alpha")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let html = String::from_utf8(body.to_vec()).unwrap();
        assert!(html.contains("src/lib.rs"));
        assert!(html.contains("zoekt-rs"));
    }

    #[tokio::test]
    async fn demo_router_keeps_json_api_available() {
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
    }
}

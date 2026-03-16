use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::Parser;
use zoekt_git::index_git_worktree;
use zoekt_index::{SHARD_FILE_EXTENSION, index_directory};
use zoekt_search::{DirectorySearcher, Searcher, ShardedSearcher};
use zoekt_web::router;

#[derive(Debug, Parser)]
struct Args {
    #[arg(long, default_value = ".")]
    path: PathBuf,
    #[arg(long, default_value = "127.0.0.1:6070")]
    listen: String,
    #[arg(long)]
    git: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let searcher: Arc<dyn Searcher> = if args.git {
        Arc::new(ShardedSearcher::new(vec![Arc::new(index_git_worktree(
            &args.path,
        )?)]))
    } else if has_shard_files(&args.path) {
        Arc::new(DirectorySearcher::open(&args.path)?)
    } else {
        Arc::new(ShardedSearcher::new(vec![Arc::new(index_directory(
            args.path.to_string_lossy(),
            &args.path,
        )?)]))
    };
    let app = router(searcher);
    let listener = tokio::net::TcpListener::bind(&args.listen).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

fn has_shard_files(path: &std::path::Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    std::fs::read_dir(path)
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

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::has_shard_files;

    #[test]
    fn detects_shard_directories() {
        let tempdir = tempdir().unwrap();
        assert!(!has_shard_files(tempdir.path()));
        std::fs::write(tempdir.path().join("repo.zoekt"), b"test").unwrap();
        assert!(has_shard_files(tempdir.path()));
    }
}

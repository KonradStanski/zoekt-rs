use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use rayon::prelude::*;
use zoekt_core::{Repository, SearchOptions, SearchResult};
use zoekt_index::{InMemoryIndex, SHARD_FILE_EXTENSION};
use zoekt_query::Query;

pub trait Searcher: Send + Sync {
    fn search(&self, query: &Query, options: &SearchOptions) -> Result<SearchResult>;
    fn list(&self) -> Vec<Repository>;
}

#[derive(Default)]
pub struct ShardedSearcher {
    shards: Vec<Arc<InMemoryIndex>>,
}

impl ShardedSearcher {
    pub fn new(shards: Vec<Arc<InMemoryIndex>>) -> Self {
        Self { shards }
    }

    pub fn push(&mut self, shard: Arc<InMemoryIndex>) {
        self.shards.push(shard);
    }
}

impl Searcher for ShardedSearcher {
    fn search(&self, query: &Query, options: &SearchOptions) -> Result<SearchResult> {
        let mut shard_results = self
            .shards
            .par_iter()
            .map(|shard| shard.search(query, options))
            .collect::<Result<Vec<_>>>()?;

        let mut result = SearchResult::default();
        for shard_result in shard_results.drain(..) {
            result.stats.shard_files_considered += shard_result.stats.shard_files_considered;
            result.stats.files_considered += shard_result.stats.files_considered;
            result.stats.files_loaded += shard_result.stats.files_loaded;
            result.stats.match_count += shard_result.stats.match_count;
            result.stats.candidate_docs += shard_result.stats.candidate_docs;
            result.files.extend(shard_result.files);
        }
        result.files.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        result.files.truncate(options.max_doc_display_count);
        Ok(result)
    }

    fn list(&self) -> Vec<Repository> {
        self.shards
            .iter()
            .map(|shard| shard.repository().clone())
            .collect()
    }
}

pub struct DirectorySearcher {
    root: PathBuf,
    shards: Vec<Arc<InMemoryIndex>>,
}

impl DirectorySearcher {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let shards = load_shards(&root)?;
        Ok(Self { root, shards })
    }

    pub fn reload(&mut self) -> Result<()> {
        self.shards = load_shards(&self.root)?;
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Searcher for DirectorySearcher {
    fn search(&self, query: &Query, options: &SearchOptions) -> Result<SearchResult> {
        ShardedSearcher::new(self.shards.clone()).search(query, options)
    }

    fn list(&self) -> Vec<Repository> {
        self.shards
            .iter()
            .map(|shard| shard.repository().clone())
            .collect()
    }
}

fn load_shards(root: &Path) -> Result<Vec<Arc<InMemoryIndex>>> {
    let mut shard_paths = fs::read_dir(root)?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false)
        })
        .filter(|entry| {
            entry
                .path()
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext == SHARD_FILE_EXTENSION)
                .unwrap_or(false)
        })
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    shard_paths.sort();

    shard_paths
        .into_iter()
        .map(|path| InMemoryIndex::open(&path).map(Arc::new))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tempfile::tempdir;
    use zoekt_core::{Repository, SearchOptions};
    use zoekt_index::{Document, InMemoryIndex, shard_file_name};
    use zoekt_query::parse;

    use crate::{DirectorySearcher, Searcher, ShardedSearcher};

    #[test]
    fn aggregates_shards() {
        let left = Arc::new(InMemoryIndex::build(
            Repository {
                name: "left".to_string(),
                ..Repository::default()
            },
            vec![Document::new("a.rs", b"hello left".to_vec())],
        ));
        let right = Arc::new(InMemoryIndex::build(
            Repository {
                name: "right".to_string(),
                ..Repository::default()
            },
            vec![Document::new("b.rs", b"hello right".to_vec())],
        ));
        let searcher = ShardedSearcher::new(vec![left, right]);

        let result = searcher
            .search(&parse("hello").unwrap(), &SearchOptions::default())
            .unwrap();
        assert_eq!(result.files.len(), 2);
    }

    #[test]
    fn directory_searcher_loads_shards_from_disk() {
        let tempdir = tempdir().unwrap();

        InMemoryIndex::build(
            Repository {
                name: "left".to_string(),
                ..Repository::default()
            },
            vec![Document::new("a.rs", "hello left")],
        )
        .write_to_path(tempdir.path().join(shard_file_name("left")))
        .unwrap();

        InMemoryIndex::build(
            Repository {
                name: "right".to_string(),
                ..Repository::default()
            },
            vec![Document::new("b.rs", "hello right")],
        )
        .write_to_path(tempdir.path().join(shard_file_name("right")))
        .unwrap();

        let searcher = DirectorySearcher::open(tempdir.path()).unwrap();
        let result = searcher
            .search(&parse("hello").unwrap(), &SearchOptions::default())
            .unwrap();

        assert_eq!(searcher.list().len(), 2);
        assert_eq!(result.files.len(), 2);
    }

    #[test]
    fn directory_searcher_reload_reflects_added_and_removed_shards() {
        let tempdir = tempdir().unwrap();
        let left_path = tempdir.path().join(shard_file_name("left"));
        let right_path = tempdir.path().join(shard_file_name("right"));

        InMemoryIndex::build(
            Repository {
                name: "left".to_string(),
                ..Repository::default()
            },
            vec![Document::new("a.rs", "alpha hello")],
        )
        .write_to_path(&left_path)
        .unwrap();

        let mut searcher = DirectorySearcher::open(tempdir.path()).unwrap();
        assert_eq!(searcher.list().len(), 1);

        InMemoryIndex::build(
            Repository {
                name: "right".to_string(),
                ..Repository::default()
            },
            vec![Document::new("b.rs", "beta hello")],
        )
        .write_to_path(&right_path)
        .unwrap();

        searcher.reload().unwrap();
        assert_eq!(searcher.list().len(), 2);

        std::fs::remove_file(left_path).unwrap();
        searcher.reload().unwrap();
        let result = searcher
            .search(&parse("hello").unwrap(), &SearchOptions::default())
            .unwrap();

        assert_eq!(searcher.list().len(), 1);
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].repository, "right");
    }
}

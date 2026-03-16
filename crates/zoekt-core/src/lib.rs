use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RepositoryBranch {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Repository {
    pub id: u32,
    pub name: String,
    pub url: Option<String>,
    pub branches: Vec<RepositoryBranch>,
    pub metadata: BTreeMap<String, String>,
    pub rank: f64,
    pub priority: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Location {
    pub byte_offset: usize,
    pub line_number: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Range {
    pub start: Location,
    pub end: Location,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Symbol {
    pub kind: Option<String>,
    pub parent: Option<String>,
    pub parent_kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LineFragmentMatch {
    pub offset: usize,
    pub length: usize,
    pub symbol: Option<Symbol>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LineMatch {
    pub line: String,
    pub line_number: usize,
    pub line_start: usize,
    pub line_end: usize,
    pub before: Vec<String>,
    pub after: Vec<String>,
    pub fragments: Vec<LineFragmentMatch>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct FileMatch {
    pub file_name: String,
    pub repository: String,
    pub language: Option<String>,
    pub line_matches: Vec<LineMatch>,
    pub score: f64,
    pub debug: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Stats {
    pub shard_files_considered: usize,
    pub files_considered: usize,
    pub files_loaded: usize,
    pub match_count: usize,
    pub candidate_docs: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SearchResult {
    pub files: Vec<FileMatch>,
    pub stats: Stats,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchOptions {
    pub max_match_count: usize,
    pub max_doc_display_count: usize,
    pub context_lines: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            max_match_count: 500,
            max_doc_display_count: 50,
            context_lines: 0,
        }
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Message(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

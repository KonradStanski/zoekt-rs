use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use memmap2::Mmap;
use regex::Regex;
use regex::bytes::RegexBuilder;
use roaring::RoaringBitmap;
use serde::{Deserialize, Serialize};
use zoekt_core::{
    FileMatch, LineFragmentMatch, LineMatch, Repository, SearchOptions, SearchResult,
};
use zoekt_languages::detect_language;
use zoekt_query::{
    MetaQuery, Query, RegexQuery, SearchTarget, SearchType, SubstringQuery, regex_literals,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Ngram(pub u32);

impl Ngram {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != 3 {
            return None;
        }
        Some(Self(
            ((bytes[0] as u32) << 16) | ((bytes[1] as u32) << 8) | bytes[2] as u32,
        ))
    }
}

pub fn extract_ngrams(bytes: &[u8]) -> Vec<Ngram> {
    let mut ngrams = Vec::new();
    for window in bytes.windows(3) {
        if let Some(ngram) = Ngram::from_bytes(window) {
            ngrams.push(ngram);
        }
    }
    ngrams
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DocumentSection {
    pub start: usize,
    pub end: usize,
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub path: String,
    pub content: Vec<u8>,
    pub branches: Vec<String>,
    pub language: Option<String>,
    pub metadata: BTreeMap<String, String>,
    pub sections: Vec<DocumentSection>,
    pub symbols: Vec<DocumentSymbol>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentSymbol {
    pub name: String,
    pub kind: String,
    pub line: String,
    pub line_number: usize,
    pub offset: usize,
    pub length: usize,
}

impl Document {
    pub fn new(path: impl Into<String>, content: impl Into<Vec<u8>>) -> Self {
        let path = path.into();
        let content = content.into();
        let language = detect_language(&path, &content);
        Self {
            symbols: extract_symbols(&content, language.as_deref()),
            language,
            path,
            content,
            branches: Vec::new(),
            metadata: BTreeMap::new(),
            sections: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct InMemoryIndex {
    repository: Repository,
    documents: Vec<Document>,
    content_postings: HashMap<Ngram, RoaringBitmap>,
    file_postings: HashMap<Ngram, RoaringBitmap>,
    symbol_postings: HashMap<Ngram, RoaringBitmap>,
}

const SHARD_MAGIC: &[u8; 8] = b"ZRKTSH01";
pub const SHARD_FILE_EXTENSION: &str = "zoekt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatchScope {
    Default,
    FileName,
    FileMatch,
    Repo,
    Impossible,
}

impl MatchScope {
    fn from_type(kind: SearchType) -> Self {
        match kind {
            SearchType::FileMatch => Self::FileMatch,
            SearchType::FileName => Self::FileName,
            SearchType::Repo => Self::Repo,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct StoredShard {
    repository: Repository,
    documents: Vec<Document>,
}

impl InMemoryIndex {
    pub fn build(repository: Repository, documents: Vec<Document>) -> Self {
        let mut content_postings: HashMap<Ngram, RoaringBitmap> = HashMap::new();
        let mut file_postings: HashMap<Ngram, RoaringBitmap> = HashMap::new();
        let mut symbol_postings: HashMap<Ngram, RoaringBitmap> = HashMap::new();

        for (doc_id, doc) in documents.iter().enumerate() {
            let doc_id = doc_id as u32;
            for ngram in extract_ngrams(&doc.content) {
                content_postings.entry(ngram).or_default().insert(doc_id);
            }
            for ngram in extract_ngrams(doc.path.as_bytes()) {
                file_postings.entry(ngram).or_default().insert(doc_id);
            }
            for symbol in &doc.symbols {
                for ngram in extract_ngrams(symbol.name.as_bytes()) {
                    symbol_postings.entry(ngram).or_default().insert(doc_id);
                }
            }
        }

        Self {
            repository,
            documents,
            content_postings,
            file_postings,
            symbol_postings,
        }
    }

    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    pub fn documents(&self) -> &[Document] {
        &self.documents
    }

    pub fn into_parts(self) -> (Repository, Vec<Document>) {
        (self.repository, self.documents)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let payload = serde_json::to_vec(&StoredShard {
            repository: self.repository.clone(),
            documents: self.documents.clone(),
        })?;
        let mut bytes = Vec::with_capacity(SHARD_MAGIC.len() + 8 + payload.len());
        bytes.extend_from_slice(SHARD_MAGIC);
        bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&payload);
        Ok(bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < SHARD_MAGIC.len() + 8 {
            return Err(anyhow!("shard is too small"));
        }

        let (magic, rest) = bytes.split_at(SHARD_MAGIC.len());
        if magic != SHARD_MAGIC {
            return Err(anyhow!("invalid shard magic"));
        }

        let (len_bytes, payload) = rest.split_at(8);
        let payload_len = u64::from_le_bytes(
            len_bytes
                .try_into()
                .map_err(|_| anyhow!("invalid shard header"))?,
        ) as usize;
        if payload.len() < payload_len {
            return Err(anyhow!("shard payload truncated"));
        }

        let stored: StoredShard = serde_json::from_slice(&payload[..payload_len])?;
        Ok(Self::build(stored.repository, stored.documents))
    }

    pub fn write_to_path(&self, path: impl AsRef<Path>) -> Result<()> {
        let bytes = self.to_bytes()?;
        let mut file = File::create(path.as_ref())?;
        file.write_all(&bytes)?;
        file.flush()?;
        Ok(())
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let file = File::open(path.as_ref())?;
        // SAFETY: The file remains alive for the lifetime of the mmap in this
        // function and we only read immutable bytes from the mapped region.
        let mmap = unsafe { Mmap::map(&file)? };
        Self::from_bytes(&mmap)
    }

    pub fn search(&self, query: &Query, options: &SearchOptions) -> Result<SearchResult> {
        let mut result = SearchResult::default();
        result.stats.shard_files_considered = self.documents.len();
        let scope = query_match_scope(query);

        if scope == MatchScope::Impossible {
            return Ok(result);
        }

        let candidate_bitmap = self.candidate_docs(query, scope);
        let candidate_ids = candidate_bitmap
            .unwrap_or_else(|| RoaringBitmap::from_iter(0..self.documents.len() as u32));
        result.stats.candidate_docs = candidate_ids.len() as usize;

        for doc_id in candidate_ids {
            let document = &self.documents[doc_id as usize];
            result.stats.files_considered += 1;
            if let Some(file_match) = self.evaluate_document(document, query, options)? {
                result.stats.files_loaded += 1;
                result.stats.match_count += file_match.line_matches.len();
                result.files.push(file_match);
                if result.files.len() >= options.max_doc_display_count {
                    break;
                }
            }
        }

        result.files.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });

        Ok(result)
    }

    fn candidate_docs(&self, query: &Query, scope: MatchScope) -> Option<RoaringBitmap> {
        if scope == MatchScope::Repo {
            return Some(if self.matches_repo_query(query, scope).ok()? {
                RoaringBitmap::from_iter(0..self.documents.len() as u32)
            } else {
                RoaringBitmap::new()
            });
        }

        match query {
            Query::Substring(q) => self.candidates_for_substring(q, scope),
            Query::Regex(q) => self.candidates_for_regex(q, scope),
            Query::And(parts) => {
                let mut acc: Option<RoaringBitmap> = None;
                for part in parts {
                    if matches!(part, Query::Not(_)) {
                        continue;
                    }
                    if let Some(next) = self.candidate_docs(part, scope) {
                        acc = Some(match acc {
                            Some(current) => current & next,
                            None => next,
                        });
                    }
                }
                acc
            }
            Query::Or(parts) => {
                let mut acc = RoaringBitmap::new();
                let mut any = false;
                for part in parts {
                    if let Some(next) = self.candidate_docs(part, scope) {
                        acc |= next;
                        any = true;
                    }
                }
                any.then_some(acc)
            }
            Query::Symbol(inner) => self.candidates_for_symbol(inner, scope),
            Query::Type { kind, child } => {
                if matches!(child.as_ref(), Query::Const(true)) {
                    None
                } else {
                    self.candidate_docs(child, MatchScope::from_type(*kind))
                }
            }
            _ => None,
        }
    }

    fn candidates_for_substring(
        &self,
        query: &SubstringQuery,
        scope: MatchScope,
    ) -> Option<RoaringBitmap> {
        let pattern = if query.case_sensitive {
            query.pattern.clone()
        } else {
            query.pattern.to_ascii_lowercase()
        };
        if pattern.len() < 3 {
            return None;
        }

        let ngrams = extract_ngrams(pattern.as_bytes());
        if ngrams.is_empty() {
            return None;
        }

        match scoped_target(query.target, scope)? {
            SearchTarget::File => intersect_postings(&self.file_postings, &ngrams),
            SearchTarget::Content => intersect_postings(&self.content_postings, &ngrams),
            SearchTarget::Both => {
                let file = intersect_postings(&self.file_postings, &ngrams);
                let content = intersect_postings(&self.content_postings, &ngrams);
                union_optional(file, content)
            }
        }
    }

    fn candidates_for_regex(&self, query: &RegexQuery, scope: MatchScope) -> Option<RoaringBitmap> {
        let literals = regex_literals(&query.pattern).ok()?;
        if literals.is_empty() {
            return None;
        }

        match scoped_target(query.target, scope)? {
            SearchTarget::File => {
                intersect_literal_candidates(&self.file_postings, &literals, query.case_sensitive)
            }
            SearchTarget::Content => intersect_literal_candidates(
                &self.content_postings,
                &literals,
                query.case_sensitive,
            ),
            SearchTarget::Both => {
                let file = intersect_literal_candidates(
                    &self.file_postings,
                    &literals,
                    query.case_sensitive,
                );
                let content = intersect_literal_candidates(
                    &self.content_postings,
                    &literals,
                    query.case_sensitive,
                );
                union_optional(file, content)
            }
        }
    }

    fn candidates_for_symbol(&self, query: &Query, scope: MatchScope) -> Option<RoaringBitmap> {
        if matches!(
            scope,
            MatchScope::FileName | MatchScope::Repo | MatchScope::Impossible
        ) {
            return None;
        }

        match query {
            Query::Substring(q) => {
                let pattern = if q.case_sensitive {
                    q.pattern.clone()
                } else {
                    q.pattern.to_ascii_lowercase()
                };
                let ngrams = extract_ngrams(pattern.as_bytes());
                if ngrams.is_empty() {
                    return None;
                }
                intersect_postings(&self.symbol_postings, &ngrams)
            }
            Query::Regex(q) => {
                let literals = regex_literals(&q.pattern).ok()?;
                if literals.is_empty() {
                    return None;
                }
                intersect_literal_candidates(&self.symbol_postings, &literals, q.case_sensitive)
            }
            Query::And(parts) => {
                let mut acc: Option<RoaringBitmap> = None;
                for part in parts {
                    let next = self.candidates_for_symbol(part, scope)?;
                    acc = Some(match acc {
                        Some(current) => current & next,
                        None => next,
                    });
                }
                acc
            }
            Query::Or(parts) => {
                let mut acc = RoaringBitmap::new();
                let mut any = false;
                for part in parts {
                    if let Some(next) = self.candidates_for_symbol(part, scope) {
                        acc |= next;
                        any = true;
                    }
                }
                any.then_some(acc)
            }
            Query::Not(_) => None,
            Query::Symbol(inner) => self.candidates_for_symbol(inner, scope),
            Query::Type { kind, child } => {
                if matches!(child.as_ref(), Query::Const(true)) {
                    None
                } else {
                    self.candidates_for_symbol(child, MatchScope::from_type(*kind))
                }
            }
            _ => None,
        }
    }

    fn evaluate_document(
        &self,
        document: &Document,
        query: &Query,
        options: &SearchOptions,
    ) -> Result<Option<FileMatch>> {
        let scope = query_match_scope(query);
        if scope == MatchScope::Impossible {
            return Ok(None);
        }

        let matched = self.matches_query(document, query, scope)?;
        if !matched {
            return Ok(None);
        }

        let line_matches = self.collect_line_matches(document, query, options, scope)?;
        if line_matches.is_empty() && !is_repo_only_query(query, scope) {
            return Ok(None);
        }

        let score = score_file_match(document, &line_matches, &self.repository);
        Ok(Some(FileMatch {
            file_name: document.path.clone(),
            repository: self.repository.name.clone(),
            language: document.language.clone(),
            line_matches,
            score,
            debug: None,
        }))
    }

    fn matches_query(&self, document: &Document, query: &Query, scope: MatchScope) -> Result<bool> {
        Ok(match query {
            Query::Const(value) => *value,
            Query::Substring(q) => self.matches_substring(document, q, scope),
            Query::Regex(q) => self.matches_regex(document, q, scope)?,
            Query::Repo(pattern) => regex::Regex::new(pattern)
                .map_err(|err| anyhow!(err))?
                .is_match(&self.repository.name),
            Query::Branch(branch) => {
                document
                    .branches
                    .iter()
                    .any(|candidate| candidate == branch)
                    || self
                        .repository
                        .branches
                        .iter()
                        .any(|candidate| candidate.name == *branch)
            }
            Query::Language(language) => document
                .language
                .as_deref()
                .map(|candidate| candidate.eq_ignore_ascii_case(language))
                .unwrap_or(false),
            Query::Symbol(inner) => {
                matches!(scope, MatchScope::Default | MatchScope::FileMatch)
                    && document
                        .symbols
                        .iter()
                        .any(|symbol| symbol_matches_query(symbol, inner, scope))
            }
            Query::Type { kind, child } => {
                if matches!(child.as_ref(), Query::Const(true)) {
                    true
                } else {
                    self.matches_query(document, child, MatchScope::from_type(*kind))?
                }
            }
            Query::Meta(MetaQuery {
                field,
                value_pattern,
            }) => self
                .repository
                .metadata
                .get(field)
                .map(|value| {
                    regex::Regex::new(value_pattern)
                        .map(|re| re.is_match(value))
                        .unwrap_or(false)
                })
                .unwrap_or(false),
            Query::Not(inner) => !self.matches_query(document, inner, scope)?,
            Query::And(parts) => {
                let mut matched = true;
                for part in parts {
                    matched &= self.matches_query(document, part, scope)?;
                    if !matched {
                        break;
                    }
                }
                matched
            }
            Query::Or(parts) => {
                let mut matched = false;
                for part in parts {
                    matched |= self.matches_query(document, part, scope)?;
                    if matched {
                        break;
                    }
                }
                matched
            }
        })
    }

    fn matches_substring(
        &self,
        document: &Document,
        query: &SubstringQuery,
        scope: MatchScope,
    ) -> bool {
        match scope {
            MatchScope::Repo => {
                contains(&self.repository.name, &query.pattern, query.case_sensitive)
            }
            MatchScope::Impossible => false,
            _ => match scoped_target(query.target, scope) {
                Some(SearchTarget::File) => {
                    contains(&document.path, &query.pattern, query.case_sensitive)
                }
                Some(SearchTarget::Content) => contains_bytes(
                    &document.content,
                    query.pattern.as_bytes(),
                    query.case_sensitive,
                ),
                Some(SearchTarget::Both) => {
                    contains(&document.path, &query.pattern, query.case_sensitive)
                        || contains_bytes(
                            &document.content,
                            query.pattern.as_bytes(),
                            query.case_sensitive,
                        )
                }
                None => false,
            },
        }
    }

    fn matches_regex(
        &self,
        document: &Document,
        query: &RegexQuery,
        scope: MatchScope,
    ) -> Result<bool> {
        if scope == MatchScope::Impossible {
            return Ok(false);
        }

        let mut builder = RegexBuilder::new(&query.pattern);
        builder.case_insensitive(!query.case_sensitive);
        let regex = builder.build()?;
        Ok(match scope {
            MatchScope::Repo => regex.is_match(self.repository.name.as_bytes()),
            _ => match scoped_target(query.target, scope) {
                Some(SearchTarget::File) => regex.is_match(document.path.as_bytes()),
                Some(SearchTarget::Content) => regex.is_match(&document.content),
                Some(SearchTarget::Both) => {
                    regex.is_match(document.path.as_bytes()) || regex.is_match(&document.content)
                }
                None => false,
            },
        })
    }

    fn matches_repo_query(&self, query: &Query, scope: MatchScope) -> Result<bool> {
        Ok(match query {
            Query::Const(value) => *value,
            Query::Substring(q) => contains(&self.repository.name, &q.pattern, q.case_sensitive),
            Query::Regex(q) => {
                let mut builder = RegexBuilder::new(&q.pattern);
                builder.case_insensitive(!q.case_sensitive);
                builder.build()?.is_match(self.repository.name.as_bytes())
            }
            Query::Repo(pattern) => regex::Regex::new(pattern)
                .map_err(|err| anyhow!(err))?
                .is_match(&self.repository.name),
            Query::Branch(branch) => self
                .repository
                .branches
                .iter()
                .any(|candidate| candidate.name == *branch),
            Query::Language(_) | Query::Symbol(_) => false,
            Query::Type { kind, child } => {
                if matches!(child.as_ref(), Query::Const(true)) {
                    true
                } else {
                    self.matches_repo_query(child, MatchScope::from_type(*kind))?
                }
            }
            Query::Meta(MetaQuery {
                field,
                value_pattern,
            }) => self
                .repository
                .metadata
                .get(field)
                .map(|value| {
                    regex::Regex::new(value_pattern)
                        .map(|re| re.is_match(value))
                        .unwrap_or(false)
                })
                .unwrap_or(false),
            Query::Not(inner) => !self.matches_repo_query(inner, scope)?,
            Query::And(parts) => {
                let mut matched = true;
                for part in parts {
                    matched &= self.matches_repo_query(part, scope)?;
                    if !matched {
                        break;
                    }
                }
                matched
            }
            Query::Or(parts) => {
                let mut matched = false;
                for part in parts {
                    matched |= self.matches_repo_query(part, scope)?;
                    if matched {
                        break;
                    }
                }
                matched
            }
        })
    }

    fn collect_line_matches(
        &self,
        document: &Document,
        query: &Query,
        options: &SearchOptions,
        scope: MatchScope,
    ) -> Result<Vec<LineMatch>> {
        if scope == MatchScope::Repo {
            return Ok(Vec::new());
        }
        if let Query::Symbol(inner) = query {
            return Ok(symbol_line_matches(document, inner, options, scope));
        }
        let mut matches = file_name_match(document, query, scope);
        matches.extend(symbol_matches_for_query(document, query, options, scope));
        let text = String::from_utf8_lossy(&document.content);
        let lines = text.lines().collect::<Vec<_>>();

        for (idx, line) in lines.iter().enumerate() {
            let fragments = line_fragments(line, query, scope)?;
            if fragments.is_empty() {
                continue;
            }
            let before = lines
                .iter()
                .skip(idx.saturating_sub(options.context_lines))
                .take(options.context_lines)
                .map(|line| (*line).to_string())
                .collect::<Vec<_>>();
            let after = lines
                .iter()
                .skip(idx + 1)
                .take(options.context_lines)
                .map(|line| (*line).to_string())
                .collect::<Vec<_>>();
            matches.push(LineMatch {
                line: (*line).to_string(),
                line_number: idx + 1,
                line_start: 0,
                line_end: line.len(),
                before,
                after,
                fragments,
            });
            if matches.len() >= options.max_match_count {
                break;
            }
        }

        dedupe_line_matches(&mut matches);
        Ok(matches)
    }
}

pub fn index_directory(
    repository_name: impl Into<String>,
    directory: &Path,
) -> Result<InMemoryIndex> {
    let repository = Repository {
        name: repository_name.into(),
        ..Repository::default()
    };
    let mut documents = Vec::new();
    let mut ignore_builder = ignore::gitignore::GitignoreBuilder::new(directory);
    let root_gitignore = directory.join(".gitignore");
    if root_gitignore.exists() {
        ignore_builder.add(root_gitignore);
    }
    let gitignore = ignore_builder.build()?;
    let mut walker = ignore::WalkBuilder::new(directory);
    walker.hidden(false).git_ignore(true).git_exclude(true);

    for entry in walker.build().filter_map(|entry| entry.ok()) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path
            .components()
            .any(|component| component.as_os_str() == ".git")
        {
            continue;
        }
        if gitignore
            .matched_path_or_any_parents(path, false)
            .is_ignore()
        {
            continue;
        }
        let relative = path.strip_prefix(directory).unwrap_or(path);
        let content = std::fs::read(path)?;
        documents.push(Document::new(relative.to_string_lossy(), content));
    }
    Ok(InMemoryIndex::build(repository, documents))
}

pub fn shard_file_name(repository_name: &str) -> PathBuf {
    let sanitized = repository_name
        .chars()
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => ch,
            _ => '_',
        })
        .collect::<String>();
    PathBuf::from(format!("{sanitized}.{SHARD_FILE_EXTENSION}"))
}

fn contains(haystack: &str, needle: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        haystack.contains(needle)
    } else {
        haystack
            .to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
    }
}

fn intersect_literal_candidates(
    postings: &HashMap<Ngram, RoaringBitmap>,
    literals: &[String],
    case_sensitive: bool,
) -> Option<RoaringBitmap> {
    let mut acc: Option<RoaringBitmap> = None;
    for literal in literals {
        let pattern = if case_sensitive {
            literal.clone()
        } else {
            literal.to_ascii_lowercase()
        };
        let ngrams = extract_ngrams(pattern.as_bytes());
        if ngrams.is_empty() {
            continue;
        }
        let next = intersect_postings(postings, &ngrams)?;
        acc = Some(match acc {
            Some(current) => current & next,
            None => next,
        });
    }
    acc
}

fn intersect_postings(
    postings: &HashMap<Ngram, RoaringBitmap>,
    ngrams: &[Ngram],
) -> Option<RoaringBitmap> {
    let mut iter = ngrams.iter();
    let first = postings.get(iter.next()?)?.clone();
    let mut acc = first;
    for ngram in iter {
        let next = postings.get(ngram)?;
        acc &= next;
    }
    Some(acc)
}

fn union_optional(
    left: Option<RoaringBitmap>,
    right: Option<RoaringBitmap>,
) -> Option<RoaringBitmap> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left | right),
        (Some(left), None) => Some(left),
        (None, Some(right)) => Some(right),
        (None, None) => None,
    }
}

fn scoped_target(target: SearchTarget, scope: MatchScope) -> Option<SearchTarget> {
    match scope {
        MatchScope::Default => Some(target),
        MatchScope::FileName => match target {
            SearchTarget::File | SearchTarget::Both => Some(SearchTarget::File),
            SearchTarget::Content => None,
        },
        MatchScope::FileMatch => match target {
            SearchTarget::Content | SearchTarget::Both => Some(SearchTarget::Content),
            SearchTarget::File => None,
        },
        MatchScope::Repo | MatchScope::Impossible => None,
    }
}

fn query_match_scope(query: &Query) -> MatchScope {
    match query {
        Query::Type { kind, child } if matches!(child.as_ref(), Query::Const(true)) => {
            MatchScope::from_type(*kind)
        }
        Query::And(parts) => {
            let mut scope = MatchScope::Default;
            for part in parts {
                let next = query_match_scope(part);
                if next == MatchScope::Default {
                    continue;
                }
                if scope == MatchScope::Default {
                    scope = next;
                    continue;
                }
                if scope != next {
                    return MatchScope::Impossible;
                }
            }
            scope
        }
        _ => MatchScope::Default,
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8], case_sensitive: bool) -> bool {
    if case_sensitive {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    } else {
        let lower_haystack = haystack
            .iter()
            .map(u8::to_ascii_lowercase)
            .collect::<Vec<_>>();
        let lower_needle = needle
            .iter()
            .map(u8::to_ascii_lowercase)
            .collect::<Vec<_>>();
        lower_haystack
            .windows(lower_needle.len())
            .any(|window| window == lower_needle)
    }
}

fn line_fragments(line: &str, query: &Query, scope: MatchScope) -> Result<Vec<LineFragmentMatch>> {
    match query {
        Query::Substring(q) => match scoped_target(q.target, scope) {
            Some(SearchTarget::Content | SearchTarget::Both) => {
                Ok(find_substring_fragments(line, &q.pattern, q.case_sensitive))
            }
            _ => Ok(Vec::new()),
        },
        Query::Regex(q) => match scoped_target(q.target, scope) {
            Some(SearchTarget::Content | SearchTarget::Both) => {
                let mut builder = regex::RegexBuilder::new(&q.pattern);
                builder.case_insensitive(!q.case_sensitive);
                let regex = builder.build()?;
                Ok(regex
                    .find_iter(line)
                    .map(|m| LineFragmentMatch {
                        offset: m.start(),
                        length: m.end() - m.start(),
                        symbol: None,
                    })
                    .collect())
            }
            _ => Ok(Vec::new()),
        },
        Query::And(parts) | Query::Or(parts) => {
            let mut out = Vec::new();
            for part in parts {
                out.extend(line_fragments(line, part, scope)?);
            }
            Ok(out)
        }
        Query::Not(inner) => line_fragments(line, inner, scope),
        Query::Type { kind, child } => {
            if matches!(child.as_ref(), Query::Const(true)) {
                Ok(Vec::new())
            } else {
                line_fragments(line, child, MatchScope::from_type(*kind))
            }
        }
        Query::Symbol(_) => Ok(Vec::new()),
        _ => Ok(Vec::new()),
    }
}

fn symbol_line_matches(
    document: &Document,
    query: &Query,
    options: &SearchOptions,
    scope: MatchScope,
) -> Vec<LineMatch> {
    if matches!(
        scope,
        MatchScope::FileName | MatchScope::Repo | MatchScope::Impossible
    ) {
        return Vec::new();
    }

    let mut matches = Vec::new();
    for symbol in &document.symbols {
        if !symbol_matches_query(symbol, query, scope) {
            continue;
        }
        let mut fragments = symbol_fragments(symbol, query, scope);
        if fragments.is_empty() {
            fragments.push(annotate_symbol_fragment(
                symbol,
                symbol.offset,
                symbol.length,
            ));
        }
        matches.push(LineMatch {
            line: symbol.line.clone(),
            line_number: symbol.line_number,
            line_start: 0,
            line_end: symbol.line.len(),
            before: Vec::new(),
            after: Vec::new(),
            fragments,
        });
        if matches.len() >= options.max_match_count {
            break;
        }
    }
    matches
}

fn symbol_matches_for_query(
    document: &Document,
    query: &Query,
    options: &SearchOptions,
    scope: MatchScope,
) -> Vec<LineMatch> {
    match query {
        Query::Symbol(inner) => symbol_line_matches(document, inner, options, scope),
        Query::And(parts) | Query::Or(parts) => {
            let mut matches = Vec::new();
            for part in parts {
                matches.extend(symbol_matches_for_query(document, part, options, scope));
            }
            dedupe_line_matches(&mut matches);
            matches.truncate(options.max_match_count);
            matches
        }
        Query::Type { kind, child } => {
            if matches!(child.as_ref(), Query::Const(true)) {
                Vec::new()
            } else {
                symbol_matches_for_query(document, child, options, MatchScope::from_type(*kind))
            }
        }
        Query::Not(_) => Vec::new(),
        _ => Vec::new(),
    }
}

fn file_name_match(document: &Document, query: &Query, scope: MatchScope) -> Vec<LineMatch> {
    let fragments = match query {
        Query::Substring(q) => match scoped_target(q.target, scope) {
            Some(SearchTarget::File | SearchTarget::Both) => {
                find_substring_fragments(&document.path, &q.pattern, q.case_sensitive)
            }
            _ => Vec::new(),
        },
        Query::Regex(q) => match scoped_target(q.target, scope) {
            Some(SearchTarget::File | SearchTarget::Both) => {
                let mut builder = regex::RegexBuilder::new(&q.pattern);
                builder.case_insensitive(!q.case_sensitive);
                builder
                    .build()
                    .ok()
                    .map(|regex| {
                        regex
                            .find_iter(document.path.as_str())
                            .map(|m| LineFragmentMatch {
                                offset: m.start(),
                                length: m.end() - m.start(),
                                symbol: None,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        },
        Query::And(parts) | Query::Or(parts) => parts
            .iter()
            .flat_map(|part| file_name_match(document, part, scope))
            .collect::<Vec<_>>()
            .into_iter()
            .flat_map(|line_match| line_match.fragments)
            .collect(),
        Query::Not(inner) => {
            return file_name_match(document, inner, scope);
        }
        Query::Type { kind, child } => {
            if matches!(child.as_ref(), Query::Const(true)) {
                return Vec::new();
            }
            return file_name_match(document, child, MatchScope::from_type(*kind));
        }
        Query::Symbol(_) => Vec::new(),
        _ => Vec::new(),
    };

    if fragments.is_empty() {
        Vec::new()
    } else {
        vec![LineMatch {
            line: document.path.clone(),
            line_number: 0,
            line_start: 0,
            line_end: document.path.len(),
            before: Vec::new(),
            after: Vec::new(),
            fragments,
        }]
    }
}

fn find_substring_fragments(
    line: &str,
    needle: &str,
    case_sensitive: bool,
) -> Vec<LineFragmentMatch> {
    if needle.is_empty() {
        return Vec::new();
    }
    let line_cmp = if case_sensitive {
        line.to_string()
    } else {
        line.to_ascii_lowercase()
    };
    let needle_cmp = if case_sensitive {
        needle.to_string()
    } else {
        needle.to_ascii_lowercase()
    };

    let mut offset = 0;
    let mut out = Vec::new();
    while let Some(found) = line_cmp[offset..].find(&needle_cmp) {
        let start = offset + found;
        out.push(LineFragmentMatch {
            offset: start,
            length: needle.len(),
            symbol: None,
        });
        offset = start + needle.len();
    }
    out
}

fn annotate_symbol_fragment(
    symbol: &DocumentSymbol,
    offset: usize,
    length: usize,
) -> LineFragmentMatch {
    LineFragmentMatch {
        offset,
        length,
        symbol: Some(zoekt_core::Symbol {
            kind: Some(symbol.kind.clone()),
            parent: None,
            parent_kind: None,
        }),
    }
}

fn dedupe_line_matches(matches: &mut Vec<LineMatch>) {
    let mut merged: BTreeMap<(usize, String), LineMatch> = BTreeMap::new();
    for line_match in matches.drain(..) {
        let key = (line_match.line_number, line_match.line.clone());
        match merged.get_mut(&key) {
            Some(existing) => {
                existing.fragments.extend(line_match.fragments);
                dedupe_fragments(&mut existing.fragments);
            }
            None => {
                let mut line_match = line_match;
                dedupe_fragments(&mut line_match.fragments);
                merged.insert(key, line_match);
            }
        }
    }
    *matches = merged.into_values().collect();
}

fn dedupe_fragments(fragments: &mut Vec<LineFragmentMatch>) {
    fragments.sort_by(|a, b| {
        a.offset
            .cmp(&b.offset)
            .then(a.length.cmp(&b.length))
            .then_with(|| {
                let a_kind = a
                    .symbol
                    .as_ref()
                    .and_then(|symbol| symbol.kind.as_deref())
                    .unwrap_or("");
                let b_kind = b
                    .symbol
                    .as_ref()
                    .and_then(|symbol| symbol.kind.as_deref())
                    .unwrap_or("");
                a_kind.cmp(b_kind)
            })
    });
    fragments.dedup_by(|left, right| {
        left.offset == right.offset
            && left.length == right.length
            && left
                .symbol
                .as_ref()
                .and_then(|symbol| symbol.kind.as_deref())
                == right
                    .symbol
                    .as_ref()
                    .and_then(|symbol| symbol.kind.as_deref())
    });
}

fn symbol_matches_query(symbol: &DocumentSymbol, query: &Query, scope: MatchScope) -> bool {
    if matches!(
        scope,
        MatchScope::FileName | MatchScope::Repo | MatchScope::Impossible
    ) {
        return false;
    }

    match query {
        Query::Const(value) => *value,
        Query::Substring(q) => contains(&symbol.name, &q.pattern, q.case_sensitive),
        Query::Regex(q) => regex::RegexBuilder::new(&q.pattern)
            .case_insensitive(!q.case_sensitive)
            .build()
            .map(|re| re.is_match(&symbol.name))
            .unwrap_or(false),
        Query::And(parts) => parts
            .iter()
            .all(|part| symbol_matches_query(symbol, part, scope)),
        Query::Or(parts) => parts
            .iter()
            .any(|part| symbol_matches_query(symbol, part, scope)),
        Query::Not(inner) => !symbol_matches_query(symbol, inner, scope),
        Query::Symbol(inner) => symbol_matches_query(symbol, inner, scope),
        Query::Type { kind, child } => {
            if matches!(child.as_ref(), Query::Const(true)) {
                true
            } else {
                symbol_matches_query(symbol, child, MatchScope::from_type(*kind))
            }
        }
        _ => false,
    }
}

fn symbol_fragments(
    symbol: &DocumentSymbol,
    query: &Query,
    scope: MatchScope,
) -> Vec<LineFragmentMatch> {
    if matches!(
        scope,
        MatchScope::FileName | MatchScope::Repo | MatchScope::Impossible
    ) {
        return Vec::new();
    }

    match query {
        Query::Substring(q) => find_substring_fragments(&symbol.line, &q.pattern, q.case_sensitive)
            .into_iter()
            .map(|fragment| annotate_symbol_fragment(symbol, fragment.offset, fragment.length))
            .collect(),
        Query::Regex(q) => regex::RegexBuilder::new(&q.pattern)
            .case_insensitive(!q.case_sensitive)
            .build()
            .ok()
            .map(|re| {
                re.find_iter(&symbol.line)
                    .map(|m| annotate_symbol_fragment(symbol, m.start(), m.end() - m.start()))
                    .collect()
            })
            .unwrap_or_default(),
        Query::And(parts) | Query::Or(parts) => parts
            .iter()
            .flat_map(|part| symbol_fragments(symbol, part, scope))
            .collect(),
        Query::Not(_) => Vec::new(),
        Query::Symbol(inner) => symbol_fragments(symbol, inner, scope),
        Query::Type { kind, child } => {
            if matches!(child.as_ref(), Query::Const(true)) {
                Vec::new()
            } else {
                symbol_fragments(symbol, child, MatchScope::from_type(*kind))
            }
        }
        _ => Vec::new(),
    }
}

fn is_repo_only_query(query: &Query, scope: MatchScope) -> bool {
    if scope == MatchScope::Repo {
        return true;
    }

    match query {
        Query::Repo(_) | Query::Branch(_) | Query::Language(_) | Query::Meta(_) => true,
        Query::And(parts) | Query::Or(parts) => {
            parts.iter().all(|part| is_repo_only_query(part, scope))
        }
        Query::Not(inner) | Query::Symbol(inner) => is_repo_only_query(inner, scope),
        Query::Type { kind, child } => {
            if matches!(child.as_ref(), Query::Const(true)) {
                MatchScope::from_type(*kind) == MatchScope::Repo
            } else {
                is_repo_only_query(child, MatchScope::from_type(*kind))
            }
        }
        _ => false,
    }
}

fn extract_symbols(content: &[u8], language: Option<&str>) -> Vec<DocumentSymbol> {
    let text = String::from_utf8_lossy(content);
    let Some(patterns) = symbol_patterns(language) else {
        return Vec::new();
    };

    let mut symbols = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        for (kind, regex) in &patterns {
            if let Some(captures) = regex.captures(line) {
                if let Some(name) = captures.name("name") {
                    symbols.push(DocumentSymbol {
                        name: name.as_str().to_string(),
                        kind: (*kind).to_string(),
                        line: line.to_string(),
                        line_number: idx + 1,
                        offset: name.start(),
                        length: name.as_str().len(),
                    });
                }
            }
        }
    }
    symbols
}

fn symbol_patterns(language: Option<&str>) -> Option<Vec<(&'static str, Regex)>> {
    let compile = |pattern: &str| Regex::new(pattern).expect("valid symbol regex");
    match language {
        Some("Rust") => Some(vec![
            (
                "function",
                compile(r"^\s*(?:pub\s+)?fn\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"),
            ),
            (
                "struct",
                compile(r"^\s*(?:pub\s+)?struct\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"),
            ),
            (
                "enum",
                compile(r"^\s*(?:pub\s+)?enum\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"),
            ),
            (
                "trait",
                compile(r"^\s*(?:pub\s+)?trait\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"),
            ),
        ]),
        Some("Go") => Some(vec![
            (
                "function",
                compile(r"^\s*func\s+(?:\([^)]*\)\s*)?(?P<name>[A-Za-z_][A-Za-z0-9_]*)"),
            ),
            (
                "type",
                compile(r"^\s*type\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"),
            ),
        ]),
        Some("Python") => Some(vec![
            (
                "function",
                compile(r"^\s*def\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"),
            ),
            (
                "class",
                compile(r"^\s*class\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"),
            ),
        ]),
        Some("JavaScript") | Some("TypeScript") => Some(vec![
            (
                "function",
                compile(r"^\s*function\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"),
            ),
            (
                "class",
                compile(r"^\s*class\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"),
            ),
            (
                "function",
                compile(r"^\s*(?:const|let|var)\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*=\s*\("),
            ),
        ]),
        _ => None,
    }
}

fn score_file_match(
    document: &Document,
    line_matches: &[LineMatch],
    repository: &Repository,
) -> f64 {
    let mut score = repository.priority + repository.rank;
    for line_match in line_matches {
        score += 1.0;
        if line_match.line_number == 0 {
            score += 2.0;
        }
        for fragment in &line_match.fragments {
            if fragment.symbol.is_some() {
                score += 3.0;
            }
            let line = &line_match.line;
            let start_boundary = fragment.offset == 0
                || !line[..fragment.offset]
                    .chars()
                    .next_back()
                    .map(char::is_alphanumeric)
                    .unwrap_or(false);
            let end = fragment.offset + fragment.length;
            let end_boundary = end >= line.len()
                || !line[end..]
                    .chars()
                    .next()
                    .map(char::is_alphanumeric)
                    .unwrap_or(false);
            if start_boundary {
                score += 0.5;
            }
            if end_boundary {
                score += 0.5;
            }
        }
    }
    score += 1.0 / (document.path.len().max(1) as f64);
    score
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;
    use zoekt_core::{Repository, SearchOptions};
    use zoekt_query::parse;

    use crate::{Document, InMemoryIndex, Ngram, extract_ngrams, index_directory, shard_file_name};

    #[test]
    fn extracts_expected_ngrams() {
        let grams = extract_ngrams(b"banana");
        assert_eq!(
            grams,
            vec![
                Ngram::from_bytes(b"ban").unwrap(),
                Ngram::from_bytes(b"ana").unwrap(),
                Ngram::from_bytes(b"nan").unwrap(),
                Ngram::from_bytes(b"ana").unwrap()
            ]
        );
    }

    #[test]
    fn searches_content_and_file_names() {
        let index = InMemoryIndex::build(
            Repository {
                name: "zoekt".to_string(),
                ..Repository::default()
            },
            vec![
                Document::new(
                    "src/main.rs",
                    b"fn main() { println!(\"hello\"); }".to_vec(),
                ),
                Document::new("README.md", b"search engine".to_vec()),
            ],
        );

        let result = index
            .search(
                &parse("hello or file:README").unwrap(),
                &SearchOptions::default(),
            )
            .unwrap();
        assert_eq!(result.files.len(), 2);
    }

    #[test]
    fn searches_language_filters() {
        let index = InMemoryIndex::build(
            Repository {
                name: "zoekt".to_string(),
                ..Repository::default()
            },
            vec![Document::new("src/main.rs", b"fn main() {}".to_vec())],
        );

        let result = index
            .search(&parse("lang:rust").unwrap(), &SearchOptions::default())
            .unwrap();
        assert_eq!(result.files.len(), 1);
    }

    #[test]
    fn shard_round_trip_preserves_repository_and_documents() {
        let repository = Repository {
            name: "roundtrip".to_string(),
            url: Some("https://example.com/roundtrip".to_string()),
            ..Repository::default()
        };
        let documents = vec![
            Document::new("src/main.rs", "fn main() { println!(\"hello\"); }"),
            Document::new("README.md", "roundtrip shard"),
        ];
        let index = InMemoryIndex::build(repository.clone(), documents.clone());

        let loaded = InMemoryIndex::from_bytes(&index.to_bytes().unwrap()).unwrap();

        assert_eq!(loaded.repository(), &repository);
        assert_eq!(loaded.documents(), documents.as_slice());
    }

    #[test]
    fn shard_written_to_disk_can_be_reloaded_and_searched() {
        let tempdir = tempdir().unwrap();
        let path = tempdir.path().join(shard_file_name("disk"));
        let index = InMemoryIndex::build(
            Repository {
                name: "disk".to_string(),
                ..Repository::default()
            },
            vec![
                Document::new("src/lib.rs", "pub fn alpha() {}"),
                Document::new("src/main.rs", "pub fn beta() {}"),
            ],
        );

        index.write_to_path(&path).unwrap();
        let loaded = InMemoryIndex::open(&path).unwrap();
        let result = loaded
            .search(&parse("alpha").unwrap(), &SearchOptions::default())
            .unwrap();

        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].file_name, "src/lib.rs");
    }

    #[test]
    fn index_directory_respects_gitignore_rules() {
        let tempdir = tempdir().unwrap();
        std::fs::write(tempdir.path().join(".gitignore"), "ignored.rs\n").unwrap();
        std::fs::create_dir_all(tempdir.path().join("src")).unwrap();
        std::fs::write(tempdir.path().join("src/kept.rs"), "pub fn kept() {}").unwrap();
        std::fs::write(tempdir.path().join("ignored.rs"), "pub fn ignored() {}").unwrap();

        let index = index_directory("fixture", tempdir.path()).unwrap();
        let result = index
            .search(&parse("pub fn ignored").unwrap(), &SearchOptions::default())
            .unwrap();

        assert!(result.files.is_empty());
        assert_eq!(index.documents().len(), 2);
        assert!(
            index
                .documents()
                .iter()
                .any(|doc| doc.path == "src/kept.rs")
        );
    }

    #[test]
    fn index_directory_skips_git_internal_files() {
        let tempdir = tempdir().unwrap();
        std::fs::create_dir_all(tempdir.path().join(".git")).unwrap();
        std::fs::write(tempdir.path().join(".git/config"), "[core]").unwrap();
        std::fs::write(tempdir.path().join("visible.rs"), "pub fn visible() {}").unwrap();

        let index = index_directory("fixture", tempdir.path()).unwrap();

        assert_eq!(index.documents().len(), 1);
        assert_eq!(index.documents()[0].path, "visible.rs");
    }

    #[test]
    fn regex_literals_reduce_candidate_docs() {
        let index = InMemoryIndex::build(
            Repository {
                name: "regex".to_string(),
                ..Repository::default()
            },
            vec![
                Document::new("alpha.rs", "alpha xxx beta"),
                Document::new("noise.rs", "alpha only"),
                Document::new("other.rs", "beta only"),
            ],
        );

        let result = index
            .search(&parse("alpha.*beta").unwrap(), &SearchOptions::default())
            .unwrap();

        assert_eq!(result.stats.candidate_docs, 1);
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].file_name, "alpha.rs");
    }

    #[test]
    fn word_boundary_matches_score_higher() {
        let index = InMemoryIndex::build(
            Repository {
                name: "score".to_string(),
                ..Repository::default()
            },
            vec![
                Document::new("word.rs", "alpha beta"),
                Document::new("partial.rs", "xalpha"),
            ],
        );

        let result = index
            .search(&parse("alpha").unwrap(), &SearchOptions::default())
            .unwrap();

        assert_eq!(result.files.len(), 2);
        assert_eq!(result.files[0].file_name, "word.rs");
        assert!(result.files[0].score > result.files[1].score);
    }

    #[test]
    fn extracts_rust_symbols_on_document_creation() {
        let document = Document::new(
            "src/lib.rs",
            "pub struct Alpha {}\nfn beta() {}\nlet gamma = 1;",
        );

        assert_eq!(document.symbols.len(), 2);
        assert_eq!(document.symbols[0].name, "Alpha");
        assert_eq!(document.symbols[0].kind, "struct");
        assert_eq!(document.symbols[1].name, "beta");
        assert_eq!(document.symbols[1].kind, "function");
    }

    #[test]
    fn symbol_queries_match_symbol_names_only() {
        let index = InMemoryIndex::build(
            Repository {
                name: "symbols".to_string(),
                ..Repository::default()
            },
            vec![
                Document::new(
                    "src/lib.rs",
                    "pub fn AlphaHandler() {}\nlet text = \"AlphaHandler\";",
                ),
                Document::new("src/other.rs", "let AlphaHandler = 1;"),
            ],
        );

        let result = index
            .search(
                &parse("sym:AlphaHandler").unwrap(),
                &SearchOptions::default(),
            )
            .unwrap();

        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].file_name, "src/lib.rs");
        assert_eq!(result.files[0].line_matches.len(), 1);
        assert!(
            result.files[0].line_matches[0].fragments[0]
                .symbol
                .is_some()
        );
    }

    #[test]
    fn symbol_matches_rank_above_plain_content_matches() {
        let index = InMemoryIndex::build(
            Repository {
                name: "symbols".to_string(),
                ..Repository::default()
            },
            vec![
                Document::new("src/symbol.rs", "pub fn AlphaHandler() {}"),
                Document::new("src/content.rs", "let msg = \"AlphaHandler\";"),
            ],
        );

        let result = index
            .search(&parse("AlphaHandler").unwrap(), &SearchOptions::default())
            .unwrap();

        assert_eq!(result.files.len(), 2);
        assert_eq!(result.files[0].file_name, "src/symbol.rs");
        assert!(result.files[0].score > result.files[1].score);
    }

    #[test]
    fn embedded_symbol_terms_produce_symbol_annotated_matches() {
        let index = InMemoryIndex::build(
            Repository {
                name: "symbols".to_string(),
                ..Repository::default()
            },
            vec![Document::new(
                "src/lib.rs",
                "pub fn AlphaHandler() {}\nlet beta = 1;",
            )],
        );

        let result = index
            .search(
                &parse("sym:AlphaHandler and beta").unwrap(),
                &SearchOptions::default(),
            )
            .unwrap();

        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].line_matches.len(), 2);
        assert!(result.files[0].line_matches.iter().any(|line| {
            line.fragments
                .iter()
                .any(|fragment| fragment.symbol.is_some())
        }));
        assert!(
            result.files[0]
                .line_matches
                .iter()
                .any(|line| line.line.contains("beta"))
        );
    }

    #[test]
    fn symbol_queries_survive_shard_roundtrip() {
        let tempdir = tempdir().unwrap();
        let path = tempdir.path().join(shard_file_name("symbols"));
        let index = InMemoryIndex::build(
            Repository {
                name: "symbols".to_string(),
                ..Repository::default()
            },
            vec![Document::new("src/lib.rs", "pub fn AlphaHandler() {}")],
        );
        index.write_to_path(&path).unwrap();

        let loaded = InMemoryIndex::open(&path).unwrap();
        let result = loaded
            .search(
                &parse("sym:AlphaHandler").unwrap(),
                &SearchOptions::default(),
            )
            .unwrap();

        assert_eq!(result.files.len(), 1);
        assert!(
            result.files[0].line_matches[0].fragments[0]
                .symbol
                .is_some()
        );
    }

    #[test]
    fn type_filename_limits_matches_to_paths() {
        let index = InMemoryIndex::build(
            Repository {
                name: "types".to_string(),
                ..Repository::default()
            },
            vec![
                Document::new("src/alpha.rs", "pub fn beta() {}"),
                Document::new("src/other.rs", "pub fn alpha() {}"),
            ],
        );

        let result = index
            .search(
                &parse("type:filename alpha").unwrap(),
                &SearchOptions::default(),
            )
            .unwrap();

        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].file_name, "src/alpha.rs");
        assert_eq!(result.files[0].line_matches.len(), 1);
        assert_eq!(result.files[0].line_matches[0].line_number, 0);
    }

    #[test]
    fn type_filematch_limits_matches_to_content() {
        let index = InMemoryIndex::build(
            Repository {
                name: "types".to_string(),
                ..Repository::default()
            },
            vec![
                Document::new("src/alpha.rs", "pub fn beta() {}"),
                Document::new("src/other.rs", "pub fn alpha() {}"),
            ],
        );

        let result = index
            .search(
                &parse("type:filematch alpha").unwrap(),
                &SearchOptions::default(),
            )
            .unwrap();

        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].file_name, "src/other.rs");
        assert_eq!(result.files[0].line_matches.len(), 1);
        assert_eq!(result.files[0].line_matches[0].line_number, 1);
    }

    #[test]
    fn type_repo_matches_repository_name() {
        let index = InMemoryIndex::build(
            Repository {
                name: "alpha-repo".to_string(),
                ..Repository::default()
            },
            vec![Document::new("src/lib.rs", "pub fn beta() {}")],
        );

        let result = index
            .search(
                &parse("type:repo alpha").unwrap(),
                &SearchOptions::default(),
            )
            .unwrap();

        assert_eq!(result.files.len(), 1);
        assert!(result.files[0].line_matches.is_empty());
        assert_eq!(result.stats.candidate_docs, 1);
    }

    #[test]
    fn conflicting_type_filters_return_no_results() {
        let index = InMemoryIndex::build(
            Repository {
                name: "types".to_string(),
                ..Repository::default()
            },
            vec![Document::new("src/alpha.rs", "pub fn alpha() {}")],
        );

        let result = index
            .search(
                &parse("type:filename type:filematch alpha").unwrap(),
                &SearchOptions::default(),
            )
            .unwrap();

        assert!(result.files.is_empty());
        assert_eq!(result.stats.candidate_docs, 0);
    }
}

# Zoekt Architecture Analysis

This document summarizes the architectural components in `~/git/zoekt` and maps them to the Rust workspace structure in this repository.

## What the Go codebase actually contains

Zoekt is not a single package. It is a layered system:

1. `api.go`
   Defines the public search/result/repository model: file and chunk matches, stats, progress, repository metadata, and the `Searcher`/`Streamer` interfaces.

2. `query/`
   Owns the search language:
   - AST types for content/file/branch/repo/language/symbol/meta filters
   - parser for the user query language
   - simplification and structural transforms
   - protobuf and custom binary encoding helpers for RPC

3. `index/`
   The core search engine and on-disk format:
   - `builder.go`, `shard_builder.go`, `write.go`: indexing pipeline and shard writer
   - `read.go`, `indexdata.go`, `indexfile.go`: mmap-friendly shard reader and metadata loading
   - `eval.go`, `matchtree.go`, `contentprovider.go`, `score.go`, `limit.go`: single-shard query evaluation, verification, ranking, truncation, snippets
   - `merge.go`, `tombstones.go`: shard merging and repository/file tombstoning
   - `bits.go`, `btree.go`, `section.go`: compact encodings and internal lookup structures

4. `search/`
   Multi-shard runtime:
   - shard loading/unloading
   - hot reloading from a directory watcher
   - parallel scheduling across shards
   - result aggregation and ranking

5. `gitindex/`
   Git ingestion:
   - repository discovery
   - remote/template metadata derivation
   - tree walking across branches
   - `.gitmodules` handling and submodule traversal
   - ignore filtering
   - integration with index building

6. `languages/`
   Language aliases and extension mapping. The Go implementation uses `go-enry` and vendored mappings.

7. `internal/archive/`
   Archive ingestion path parallel to git ingestion.

8. `web/` and `cmd/zoekt-webserver`
   User-facing HTTP/JSON/HTML serving and health endpoints.

9. `grpc/` and Sourcegraph-specific commands
   RPC transport, operational services, metrics, tracing, indexserver integration, and mirroring binaries for multiple code hosts.

## Core architectural ideas in Zoekt

### 1. Positional trigram indexing

The central design is a positional trigram index. Go’s `doc/design.md` makes the core tradeoff explicit:

- build postings for 3-byte/3-rune windows,
- search by intersecting a small number of postings lists,
- verify candidate documents exactly afterwards,
- keep shards mmap-friendly so the index can live mostly on SSD.

This is the heart of `index/`.

### 2. A two-stage search pipeline

The Go search path is layered:

1. simplify the query against shard/repository metadata,
2. derive candidate documents from positive atoms,
3. evaluate a match tree with increasing cost,
4. load file content only when needed,
5. verify exact substring/regex matches,
6. score and truncate.

This is why `eval.go`, `matchtree.go`, and `contentprovider.go` are the most important engine files.

### 3. Shards are the operational unit

Shards are not just a storage detail. They are also:

- the mmap unit,
- the unit of parallelism,
- the unit of upgrade/versioning,
- the unit loaded/unloaded by the runtime watcher.

That makes `index/` and `search/` tightly connected even though they are separate packages.

### 4. Query semantics are richer than plain text search

The query layer supports:

- implicit `AND`,
- explicit `or`,
- negation,
- file/content targeting,
- repo/branch filters,
- language filters,
- symbol search,
- metadata/raw-config filters,
- structured transport via protobuf.

Porting the engine without porting the query layer would lose a major part of Zoekt’s real behavior.

### 5. Search quality is tied to indexing metadata

Ranking depends on more than match count:

- word boundary quality,
- symbol sections from ctags,
- filename quality,
- repository priority/rank,
- optional BM25-like scoring,
- context extraction and chunk merging.

That means indexing, storage, and search cannot be ported in isolation if parity is the target.

## Test surface in the Go repository

The repository has a broad verification surface. A quick inventory of `_test.go` files shows approximately:

- `index`: 170 tests, 8 benchmarks
- `search`: 26 tests, 2 benchmarks
- `gitindex`: 23 tests, 1 benchmark
- `query`: 13 tests, 5 benchmarks
- `web`: 12 tests
- `internal/e2e`: 20 tests
- `languages`: 13 tests
- `ignore`: 2 tests

The `index` package is the dominant parity risk. Most subtle behavioral regressions will show up there first.

## Recommended Rust crate split

The Rust port should follow subsystem seams, not just source directories:

1. `zoekt-core`
   Shared API model and search/result types.

2. `zoekt-query`
   Query AST, parser, simplifier, and future wire-format support.

3. `zoekt-languages`
   Language detection and alias helpers. Use existing crates instead of recreating Linguist mappings.

4. `zoekt-index`
   Documents, ngrams, postings, shard layout, reader/writer, and single-shard search execution.

5. `zoekt-search`
   Multi-shard scheduling, aggregation, and directory-backed runtime.

6. `zoekt-git`
   Git/worktree ingestion and repository metadata extraction.

7. `zoekt-web`
   HTTP/JSON serving, request parsing, and health endpoints.

8. `zoekt-test-support`
   Shared fixtures, parity helpers, and future Go-vs-Rust compatibility harnesses.

9. `apps/*`
   User-facing binaries equivalent to the Go `cmd/` tools.

## Existing Rust crates worth using

The first-pass replacements that map well to Zoekt’s Go dependencies are:

- `linguist` for language detection and vendored-file classification.
- `regex` and `regex-automata` for exact verification and more advanced regexp execution.
- `roaring` for compressed bitmap candidate sets.
- `memmap2` for mmap-based shard readers.
- `gix` for Git repository access and metadata extraction.

Sources:

- `linguist`: https://docs.rs/crate/linguist/0.1.1
- `regex-automata`: https://docs.rs/regex-automata/latest/regex_automata/
- `roaring`: https://docs.rs/roaring/latest/roaring/
- `memmap2`: https://docs.rs/memmap2/latest/memmap2/
- `gix`: https://docs.rs/gix/latest/gix/

## Porting order

The safest order is:

1. shared models and query layer
2. language detection and test utilities
3. single-shard indexing/search
4. multi-shard runtime
5. git/archive ingestion
6. web/RPC surfaces
7. command parity
8. full test and benchmark parity

That order minimizes rework because almost every other subsystem depends on the first three.


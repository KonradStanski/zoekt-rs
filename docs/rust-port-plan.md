# Rust Port Plan

This plan is structured around parity milestones instead of directory-by-directory translation.

## Phase 0: Workspace and contracts

Deliverables:

- Cargo workspace with crate boundaries matching the Go architecture
- shared data model in `zoekt-core`
- query AST/parser in `zoekt-query`
- baseline tests and benchmarks

Success criteria:

- crates compile independently
- query parser covers the current user language shape
- public result/search types are stable enough for other crates to depend on

## Phase 1: Indexing and single-shard search parity

Deliverables:

- `Document` and repository metadata model
- trigram extraction and postings builders
- shard reader/writer abstractions
- exact verification for substring and regex matches
- scoring and truncation primitives

Go sources to port carefully:

- `index/builder.go`
- `index/shard_builder.go`
- `index/write.go`
- `index/read.go`
- `index/indexdata.go`
- `index/eval.go`
- `index/matchtree.go`
- `index/contentprovider.go`
- `index/score.go`
- `index/limit.go`

Success criteria:

- Rust passes the equivalent of the core `index/*_test.go` behavior groups
- fixed fixtures can be written and re-read without loss
- search correctness matches Go on representative corpus snapshots

## Phase 2: Multi-shard runtime parity

Deliverables:

- sharded searcher
- directory watcher/hot reload
- scheduler and aggregation

Go sources:

- `search/shards.go`
- `search/watcher.go`
- `search/sched.go`
- `search/aggregate.go`

Success criteria:

- shard ordering and aggregation behavior match Go
- hot reload does not leak or double-load shards
- benchmarks exist for steady-state and reload-heavy paths

## Phase 3: Ingestion parity

Deliverables:

- local directory indexer
- git repository indexer
- archive ingestion
- submodule handling
- ignore filtering

Go sources:

- `gitindex/index.go`
- `gitindex/tree.go`
- `gitindex/submodule.go`
- `ignore/ignore.go`
- `internal/archive/index.go`

Success criteria:

- local repos can be indexed from Rust binaries
- ignore behavior and repository metadata generation are regression tested
- submodule behavior is covered by fixtures

## Phase 4: Interface parity

Deliverables:

- HTTP JSON API
- health endpoints
- CLI equivalents for common `cmd/` binaries
- later: gRPC and mirror/indexserver tooling

Go sources:

- `web/server.go`
- `web/api.go`
- `cmd/zoekt`
- `cmd/zoekt-index`
- `cmd/zoekt-git-index`
- `cmd/zoekt-webserver`

Success criteria:

- simple end-to-end indexing and searching works from CLI and HTTP
- API payloads are documented and tested

## Test migration plan

The Go tests should be ported in waves:

1. Query tests
   - parser
   - AST round-trips
   - regexp optimization expectations

2. Index unit tests
   - ngrams
   - delta encodings
   - read/write
   - search semantics
   - Unicode handling
   - symbol behavior

3. Search runtime tests
   - shard ordering
   - filtering
   - concurrency/scheduler behavior

4. Git/archive tests
   - repo discovery
   - tree walking
   - ignore rules
   - submodules

5. Web and E2E tests
   - API formatting
   - health
   - context lines
   - crash resilience

## Performance testing plan

Performance needs dedicated coverage instead of reusing correctness tests:

- criterion microbenchmarks for:
  - query parsing
  - trigram extraction
  - postings intersection
  - regex verification
  - result ranking

- corpus-level integration benchmarks for:
  - indexing throughput
  - cold search latency
  - warm search latency
  - multi-shard aggregation latency

- fixture sets:
  - tiny deterministic corpus for unit regression
  - medium mixed-language corpus
  - large corpus mirrored from Go fixtures or public repositories

- metrics to track:
  - wall time
  - docs scanned
  - candidate docs
  - bytes read
  - peak RSS

## What has been implemented in this repository so far

Implemented now:

- workspace structure
- shared models
- query parser
- language detection wrapper
- initial trigram-backed in-memory index
- persisted shard serialization and mmap-backed loading
- sharded aggregation
- reloadable directory-backed searcher
- archive ingestion and archive-index CLI
- ignore-aware local directory indexing
- git/worktree ingestion
- axum-based JSON API
- initial unit tests and criterion benches

Not yet at Go parity:

- mmap shard file format compatibility
- ctags/symbol indexing parity
- advanced regex atom extraction and match-tree pruning
- directory watching
- shard tombstones/merge flows
- gRPC and Sourcegraph-specific operational services

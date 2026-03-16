use criterion::{Criterion, criterion_group, criterion_main};
use tempfile::tempdir;
use zoekt_core::Repository;
use zoekt_index::{Document, InMemoryIndex, shard_file_name};
use zoekt_search::DirectorySearcher;

fn bench_directory_reload(c: &mut Criterion) {
    let tempdir = tempdir().expect("tempdir");
    for shard in 0..16 {
        InMemoryIndex::build(
            Repository {
                name: format!("repo-{shard}"),
                ..Repository::default()
            },
            (0..64)
                .map(|doc| {
                    Document::new(
                        format!("src/{shard}-{doc}.rs"),
                        format!("pub fn symbol_{shard}_{doc}() {{ println!(\"hello\"); }}"),
                    )
                })
                .collect(),
        )
        .write_to_path(
            tempdir
                .path()
                .join(shard_file_name(&format!("repo-{shard}"))),
        )
        .expect("write shard");
    }

    let mut searcher = DirectorySearcher::open(tempdir.path()).expect("open searcher");
    c.bench_function("directory_searcher_reload_16x64", |b| {
        b.iter(|| searcher.reload().expect("reload"))
    });
}

criterion_group!(benches, bench_directory_reload);
criterion_main!(benches);

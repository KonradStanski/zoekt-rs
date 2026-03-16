use criterion::{Criterion, criterion_group, criterion_main};
use zoekt_core::{Repository, SearchOptions};
use zoekt_index::{Document, InMemoryIndex};
use zoekt_query::parse;

fn bench_search(c: &mut Criterion) {
    let documents = (0..1_000)
        .map(|idx| {
            Document::new(
                format!("src/file_{idx}.rs"),
                format!("fn symbol_{idx}() {{ println!(\"hello zoekt {idx}\"); }}"),
            )
        })
        .collect::<Vec<_>>();
    let index = InMemoryIndex::build(
        Repository {
            name: "bench".to_string(),
            ..Repository::default()
        },
        documents,
    );
    let query = parse("hello zoekt").unwrap();
    let options = SearchOptions::default();

    c.bench_function("search 1000 docs", |b| {
        b.iter(|| index.search(&query, &options).expect("search succeeds"))
    });
}

criterion_group!(benches, bench_search);
criterion_main!(benches);

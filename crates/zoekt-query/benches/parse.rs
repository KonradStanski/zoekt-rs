use criterion::{Criterion, criterion_group, criterion_main};
use zoekt_query::parse;

fn bench_parse(c: &mut Criterion) {
    c.bench_function("parse mixed query", |b| {
        b.iter(|| {
            parse("repo:zoekt lang:rust (index or query) file:src/.* type:filematch")
                .expect("query parses")
        })
    });
}

criterion_group!(benches, bench_parse);
criterion_main!(benches);

//! Parser benchmarks. Run: `cargo bench 2>&1 | tee bench.txt`

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use telluride::url::Url;

fn bench_url(c: &mut Criterion) {
    c.bench_function("url_parse_join", |b| {
        b.iter(|| {
            let base = Url::parse(black_box("https://example.com/a/b/c.html?x=1#f")).unwrap();
            black_box(base.join("../d/e.mp4?y=2").unwrap())
        })
    });
}

criterion_group!(benches, bench_url);
criterion_main!(benches);

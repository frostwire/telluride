#![allow(missing_docs)] // criterion_group! expands to undocumented public items

//! Copy-loop throughput: the real downloader (64 KiB buffer, progress
//! accounting, `.part` + rename) against a plain `std::io::copy` into a file,
//! both reading the same in-memory 32 MiB body and doing the same file
//! operations (fresh `.part`, rename). The difference is the cost of the
//! downloader's bookkeeping. Disk noise dominates run to run: compare medians
//! of repeated runs. Run: `cargo bench --bench download`.

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;
use telluride::download::progress::Reporter;
use telluride::download::transfer::{download_file, Job, TransferConfig};
use telluride::error::{Error, Result};
use telluride::http::{Fetcher, Request, Response, Stream};

const BODY_LEN: usize = 32 * 1024 * 1024;

struct SharedBody {
    data: Arc<Vec<u8>>,
    pos: usize,
}

impl Read for SharedBody {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

struct MemoryFetcher(Arc<Vec<u8>>);

impl Fetcher for MemoryFetcher {
    fn fetch(&self, _req: &Request) -> Result<Response> {
        Err(Error::Network("not used".into()))
    }
    fn open(&self, _req: &Request) -> Result<Stream> {
        Ok(Stream {
            status: 200,
            headers: BTreeMap::from([("content-length".to_string(), self.0.len().to_string())]),
            reader: Box::new(SharedBody {
                data: Arc::clone(&self.0),
                pos: 0,
            }),
        })
    }
}

fn bench_copy(c: &mut Criterion) {
    let data = Arc::new(vec![0xA5u8; BODY_LEN]);
    let dir = std::env::temp_dir().join(format!("telluride-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dest = dir.join("out.bin");
    let part = dir.join("out.bin.part");
    let mut g = c.benchmark_group("copy_32MiB");
    g.throughput(Throughput::Bytes(BODY_LEN as u64));
    g.sample_size(30).measurement_time(Duration::from_secs(10));

    g.bench_function("std_io_copy_baseline", |b| {
        b.iter(|| {
            let mut src = SharedBody {
                data: Arc::clone(&data),
                pos: 0,
            };
            // Same file operations as the downloader: fresh .part, then rename.
            let _ = std::fs::remove_file(&dest);
            let mut f = std::fs::File::create(&part).unwrap();
            let n = std::io::copy(&mut src, &mut f).unwrap();
            std::fs::rename(&part, &dest).unwrap();
            std::hint::black_box(n)
        })
    });

    let fetcher = MemoryFetcher(Arc::clone(&data));
    let cfg = TransferConfig {
        retries: 0,
        backoff: Duration::ZERO,
        progress_interval: Duration::from_millis(500),
    };
    let headers = BTreeMap::new();
    g.bench_function("download_file", |b| {
        b.iter(|| {
            let _ = std::fs::remove_file(&dest);
            let mut sink = std::io::sink();
            let mut rep = Reporter::new(&mut sink, cfg.progress_interval);
            let job = Job {
                url: "https://bench.invalid/x",
                headers: &headers,
                chunk_size: None,
                dest: &dest,
            };
            std::hint::black_box(download_file(&fetcher, &job, &cfg, &mut rep).unwrap())
        })
    });
    g.finish();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same 64 KiB read/write loop as the downloader, into a sink, with and
/// without the per-read progress accounting: isolates its cost from disk noise.
fn bench_accounting(c: &mut Criterion) {
    use std::io::Write;
    let data = Arc::new(vec![0xA5u8; BODY_LEN]);
    let mut g = c.benchmark_group("accounting_32MiB");
    g.throughput(Throughput::Bytes(BODY_LEN as u64));
    g.bench_function("std_io_copy_to_sink", |b| {
        b.iter(|| {
            let mut src = SharedBody {
                data: Arc::clone(&data),
                pos: 0,
            };
            std::hint::black_box(std::io::copy(&mut src, &mut std::io::sink()).unwrap())
        })
    });
    g.bench_function("loop_64k_with_progress", |b| {
        b.iter(|| {
            let mut src = SharedBody {
                data: Arc::clone(&data),
                pos: 0,
            };
            let mut sink = std::io::sink();
            let mut lines = Vec::new();
            let mut rep = Reporter::new(&mut lines, Duration::from_millis(500));
            let mut buf = vec![0u8; 64 * 1024];
            let mut got = 0u64;
            loop {
                let n = src.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                sink.write_all(&buf[..n]).unwrap();
                got += n as u64;
                rep.update(got, Some(BODY_LEN as u64), None);
            }
            std::hint::black_box(got)
        })
    });
    g.finish();
}

criterion_group!(benches, bench_copy, bench_accounting);
criterion_main!(benches);

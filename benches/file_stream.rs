use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use headers::HeaderMap;
use http::{Method, header::RANGE};
use http_body_util::BodyExt;
use static_web_server::directory_listing::DirListFmt;
use static_web_server::static_files::{self, HandleOpts};
use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

/// Polls `fut` without a Tokio runtime, where a file stream reads every chunk on the
/// polling thread, as it does for cached files in production.
///
/// CodSpeed's CPU simulation stretches some reads past the stream's slow-read limit. With
/// a runtime, the stream would move those reads to the blocking pool, and the benchmark
/// would measure thread handoffs that depend on timing.
fn block_on<F: Future>(fut: F) -> F::Output {
    match pin!(fut).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("a file stream waited without a runtime"),
    }
}

async fn stream_file(base_path: &PathBuf, uri_path: &str, headers: &HeaderMap) -> usize {
    let resp = static_files::handle(&HandleOpts {
        method: &Method::GET,
        headers,
        base_path,
        uri_path,
        uri_query: None,
        rewritten_from: None,
        index_files: &["index.html"],
        memory_cache: None,
        dir_listing: false,
        dir_listing_order: 6,
        dir_listing_format: &DirListFmt::Html,
        dir_listing_download: &[],
        dir_listing_download_rules: None,
        redirect_trailing_slash: true,
        compression_static: false,
        etag: true,
        include_hidden: false,
        follow_symlinks: true,
    })
    .await
    .expect("static_files::handle failed")
    .resp;

    let mut body = resp.into_body();
    let mut total = 0;
    while let Some(frame) = body.frame().await {
        if let Ok(data) = frame.expect("frame error").into_data() {
            total += data.len();
        }
    }
    total
}

fn file_stream_benchmark(c: &mut Criterion) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonicalize");
    let size_4k = 4 * 1024;
    let size_64k = 64 * 1024;
    let size_1m = 1024 * 1024;
    std::fs::write(root.join("payload_4k.bin"), vec![0x42u8; size_4k]).expect("write 4k");
    std::fs::write(root.join("payload_64k.bin"), vec![0x42u8; size_64k]).expect("write 64k");
    std::fs::write(root.join("payload_1m.bin"), vec![0x42u8; size_1m]).expect("write 1m");

    let empty_headers = HeaderMap::new();
    let mut range_headers = HeaderMap::new();
    range_headers.insert(RANGE, "bytes=65536-131071".parse().expect("range header"));

    // Warm the containment cache and OS page cache before timing.
    assert_eq!(
        block_on(stream_file(&root, "/payload_4k.bin", &empty_headers)),
        size_4k
    );
    assert_eq!(
        block_on(stream_file(&root, "/payload_64k.bin", &empty_headers)),
        size_64k
    );
    assert_eq!(
        block_on(stream_file(&root, "/payload_1m.bin", &empty_headers)),
        size_1m
    );

    let mut group = c.benchmark_group("file_stream");

    group.throughput(Throughput::Bytes(size_4k as u64));
    group.bench_function("disk_4k", |b| {
        b.iter(|| block_on(stream_file(&root, "/payload_4k.bin", &empty_headers)))
    });

    group.throughput(Throughput::Bytes(size_64k as u64));
    group.bench_function("disk_64k", |b| {
        b.iter(|| block_on(stream_file(&root, "/payload_64k.bin", &empty_headers)))
    });

    group.throughput(Throughput::Bytes(size_1m as u64));
    group.bench_function("disk_1m", |b| {
        b.iter(|| block_on(stream_file(&root, "/payload_1m.bin", &empty_headers)))
    });

    group.throughput(Throughput::Bytes(size_64k as u64));
    group.bench_function("range_64k_nonzero_offset", |b| {
        b.iter(|| block_on(stream_file(&root, "/payload_1m.bin", &range_headers)))
    });

    group.finish();
}

criterion_group!(file_stream_bench, file_stream_benchmark);
criterion_main!(file_stream_bench);

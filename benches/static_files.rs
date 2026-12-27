use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use headers::HeaderMap;
use http::{Method, StatusCode, header::IF_NONE_MATCH};
use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use static_web_server::directory_listing::DirListFmt;
use static_web_server::static_files::{self, HandleOpts};

#[derive(Debug)]
struct Inputs<'a> {
    base_path: &'a std::path::Path,
    uri_path: &'a str,
}
impl std::fmt::Display for Inputs<'_> {
    fn fmt(&self, fmt: &mut std::fmt::Formatter<'_>) -> Result<(), std::fmt::Error> {
        write!(fmt, "{:?}", self)
    }
}

fn sanitize_path_benchmark(c: &mut Criterion) {
    let base_path = std::path::Path::new("root/../");
    let uri_path: &str = "../assets/../../.../image.jpg";
    let inputs = Inputs {
        base_path,
        uri_path,
    };
    c.bench_with_input(BenchmarkId::new("path_inputs", &inputs), &inputs, |b, s| {
        b.iter(|| static_files::sanitize_path(s.base_path, s.uri_path))
    });
}

/// Polls `fut` without a Tokio runtime: a response without content never waits.
fn block_on<F: Future>(fut: F) -> F::Output {
    match pin!(fut).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("a response without content waited"),
    }
}

async fn serve(base_path: &PathBuf, uri_path: &str, headers: &HeaderMap) -> StatusCode {
    static_files::handle(&HandleOpts {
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
    .resp
    .status()
}

fn conditional_304_benchmark(c: &mut Criterion) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonicalize");
    std::fs::write(root.join("logo.png"), vec![0x42u8; 4096]).expect("write logo.png");
    std::fs::create_dir(root.join("docs")).expect("create docs");
    std::fs::write(root.join("docs/index.html"), "<p>docs</p>").expect("write index.html");

    let mut headers = HeaderMap::new();
    headers.insert(IF_NONE_MATCH, "*".parse().expect("if-none-match header"));

    for (name, uri_path) in [("cond_304_file", "/logo.png"), ("cond_304_index", "/docs/")] {
        assert_eq!(
            block_on(serve(&root, uri_path, &headers)),
            StatusCode::NOT_MODIFIED
        );
        c.bench_function(name, |b| {
            b.iter(|| block_on(serve(&root, uri_path, &headers)))
        });
    }
}

criterion_group!(
    static_files_bench,
    sanitize_path_benchmark,
    conditional_304_benchmark
);
criterion_main!(static_files_bench);

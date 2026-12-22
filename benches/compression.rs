// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

use bytes::Bytes;
use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use http::{
    HeaderMap, HeaderValue, Method,
    header::{ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE},
};
use http_body_util::BodyExt as _;
use hyper::Response;
use static_web_server::{body, compression, settings::CompressionLevel};

fn sample_payload(size: usize) -> Bytes {
    let chunk = b"function renderCard(state, props) { return `<article class=\"card\">${state.title}: ${props.value}</article>`; }\n";
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        let rem = (size - out.len()).min(chunk.len());
        out.extend_from_slice(&chunk[..rem]);
    }
    Bytes::from(out)
}

fn accept_encoding_headers(value: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_str(value).unwrap());
    headers
}

fn dynamic_compression_benchmark(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio current-thread runtime");

    let payloads = [("4kib", 4 * 1024usize), ("64kib", 64 * 1024usize)];
    let codings = ["br", "gzip", "zstd"];

    let mut group = c.benchmark_group("compression/dynamic");
    for (size_label, size) in payloads {
        let payload = sample_payload(size);
        let len_header = HeaderValue::from_str(&size.to_string()).unwrap();
        group.throughput(Throughput::Bytes(size as u64));

        for coding in codings {
            let headers = accept_encoding_headers(coding);
            group.bench_with_input(BenchmarkId::new(coding, size_label), &payload, |b, data| {
                b.iter(|| {
                    let mut resp = Response::new(body::full(data.clone()));
                    resp.headers_mut().insert(
                        CONTENT_TYPE,
                        HeaderValue::from_static("application/javascript"),
                    );
                    resp.headers_mut()
                        .insert(CONTENT_LENGTH, len_header.clone());

                    let encoded =
                        compression::auto(&Method::GET, &headers, CompressionLevel::Default, resp)
                            .unwrap();
                    rt.block_on(async { encoded.into_body().collect().await.unwrap().to_bytes() })
                })
            });
        }
    }
    group.finish();
}

criterion_group!(compression_bench, dynamic_compression_benchmark);
criterion_main!(compression_bench);

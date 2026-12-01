// Compare exact-address and CIDR proxy matching over a mixed batch
// of trusted and untrusted addresses.

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use static_web_server::settings::trusted_proxy::TrustedProxy;
use std::net::IpAddr;

fn trusted_proxy_benchmark(c: &mut Criterion) {
    let exact: IpAddr = "192.0.2.1".parse().unwrap();

    let exact_proxy = TrustedProxy::from(exact);
    let ipv4_proxy: TrustedProxy = "192.0.2.0/24".parse().unwrap();
    let ipv6_proxy: TrustedProxy = "2001:db8::/64".parse().unwrap();

    let ipv4_addresses: Vec<IpAddr> = ["192.0.2.1", "192.0.2.42", "192.0.3.1", "::ffff:192.0.2.1"]
        .iter()
        .cycle()
        .take(64)
        .map(|address| address.parse().unwrap())
        .collect();

    let ipv6_addresses: Vec<IpAddr> = [
        "2001:db8::1",
        "2001:db8::42",
        "2001:db8:0:1::1",
        "192.0.2.1",
    ]
    .iter()
    .cycle()
    .take(64)
    .map(|address| address.parse().unwrap())
    .collect();

    // Reference: the original canonical exact-address comparison.
    c.bench_function("trusted_proxy/original_exact", |b| {
        b.iter(|| {
            let mut matched = 0_usize;
            for &address in black_box(&ipv4_addresses) {
                if black_box(exact).to_canonical() == address.to_canonical() {
                    matched += 1;
                }
            }
            black_box(matched)
        })
    });

    c.bench_function("trusted_proxy/exact", |b| {
        b.iter(|| {
            let mut matched = 0_usize;
            for &address in black_box(&ipv4_addresses) {
                if black_box(&exact_proxy).contains(address) {
                    matched += 1;
                }
            }
            black_box(matched)
        })
    });

    c.bench_function("trusted_proxy/ipv4_cidr", |b| {
        b.iter(|| {
            let mut matched = 0_usize;
            for &address in black_box(&ipv4_addresses) {
                if black_box(&ipv4_proxy).contains(address) {
                    matched += 1;
                }
            }
            black_box(matched)
        })
    });

    c.bench_function("trusted_proxy/ipv6_cidr", |b| {
        b.iter(|| {
            let mut matched = 0_usize;
            for &address in black_box(&ipv6_addresses) {
                if black_box(&ipv6_proxy).contains(address) {
                    matched += 1;
                }
            }
            black_box(matched)
        })
    });
}

criterion_group!(security_trusted_proxy, trusted_proxy_benchmark);
criterion_main!(security_trusted_proxy);

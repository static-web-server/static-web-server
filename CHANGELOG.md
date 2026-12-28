# Static Web Server v3 - Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [v3.0.0-beta.7] - 2026-12-28

This beta adds opt-in limits for on-the-fly compression, speeds up file streaming and conditional requests, and leaves entries matched by URL rules out of directory listings. It also includes security fixes. The related advisories will be published separately soon.

### Added

- **On-the-fly compression limits.** Added `--compression-max-size` to send larger responses uncompressed and `--compression-max-concurrent` to cap how many responses are compressed at once, with environment variable and TOML support. Both default to `0` (no limit). ([#864](https://github.com/static-web-server/static-web-server/pull/864) by [@joseluisq](https://github.com/joseluisq))

### Changed

- **Breaking:** **Directory listings skip entries matched by URL rules.** An entry whose URL matches a `[[advanced.redirects]]` or `[[advanced.rewrites]]` source for the request host is left out of the HTML and JSON listing and its counts. Listings without such rules don't change. ([#882](https://github.com/static-web-server/static-web-server/pull/882) by [@joseluisq](https://github.com/joseluisq))
- **Smaller Brotli and Zstd encoders.** On-the-fly Brotli and Zstd size their window from the response `Content-Length`, which cuts peak memory per response, up to 833 MiB down to 2 MiB with Zstd at `best` for a 64 KiB file. Zstd windows stay within 8 MiB, so clients that enforce RFC 9659 can decode `best` responses. ([#864](https://github.com/static-web-server/static-web-server/pull/864) by [@joseluisq](https://github.com/joseluisq))
- **Faster file streaming.** Files stream in 64 KiB chunks (128 KiB on ZFS and NFS) without extra copies, up to 2.6× faster for 1 MiB files. A stalled HTTP/1 client holds at most 192 KiB of queued response data. ([#865](https://github.com/static-web-server/static-web-server/pull/865), [#867](https://github.com/static-web-server/static-web-server/pull/867) by [@joseluisq](https://github.com/joseluisq))
- **Slow storage off the worker threads.** After a file read takes longer than 500 µs, the next chunks are read on the blocking thread pool, so other connections keep being served. `--max-blocking-threads` limits these reads. ([#869](https://github.com/static-web-server/static-web-server/pull/869) by [@joseluisq](https://github.com/joseluisq))
- **Conditional requests without opening the file.** `304`, `412` and `416` responses are answered from metadata, about 6× faster for a `304`. A file that exists but can't be opened now gets these statuses instead of `403` when no content is needed. ([#879](https://github.com/static-web-server/static-web-server/pull/879) by [@joseluisq](https://github.com/joseluisq))
- **Replace unmaintained `chrono` crate by `time`.** The directory listing formats dates with the `time` crate, already used by the access log, and `chrono` is removed. ([#870](https://github.com/static-web-server/static-web-server/pull/870) by [@harshbhx](https://github.com/harshbhx))
- **Stricter lints.** Production code now denies `unwrap`, `expect`, panics, lossy casts and indexing that can panic. ([#873](https://github.com/static-web-server/static-web-server/pull/873), [#874](https://github.com/static-web-server/static-web-server/pull/874), [#875](https://github.com/static-web-server/static-web-server/pull/875), [#876](https://github.com/static-web-server/static-web-server/pull/876) by [@joseluisq](https://github.com/joseluisq))
- **Dependency and image updates.** Updated dependencies, Debian images to `13.8-slim` and the AI agent instructions. ([#877](https://github.com/static-web-server/static-web-server/pull/877), [#880](https://github.com/static-web-server/static-web-server/pull/880), [#881](https://github.com/static-web-server/static-web-server/pull/881) by [@joseluisq](https://github.com/joseluisq))

### Fixed

- **Abort when the OS refuses a thread.** At a thread limit such as cgroup `pids.max`, a blocking task now waits for a free pool thread instead of aborting the server. SWS keeps one extra pool thread and rejects `--max-blocking-threads 0`. ([#872](https://github.com/static-web-server/static-web-server/pull/872) by [@joseluisq](https://github.com/joseluisq))
- **Slow file reads on 32-bit musl.** Those builds read 16 KiB chunks, avoiding a slowdown from musl's allocator with larger chunks. ([#868](https://github.com/static-web-server/static-web-server/pull/868) by [@joseluisq](https://github.com/joseluisq))

For more details see the [v3.0.0-beta.7 milestone][v300beta7-milestone] and the full changelog [v3.0.0-beta.6...v3.0.0-beta.7][v300beta7-diff].

## [v3.0.0-beta.6] - 2026-12-16

This beta adds image format negotiation, CIDR networks in trusted proxies, custom headers for the fallback page and OpenTelemetry field names in request log lines, alongside HTTP/2 `HEAD` and ALPN fixes.

### Added

- **Image format negotiation.** Added `--image-negotiation` to serve `photo.jpg.avif` or `photo.jpg.webp` for a JPEG, PNG or GIF request when the client's `Accept` header names that format. Those image responses carry `Vary: Accept`. Off by default. ([#831](https://github.com/static-web-server/static-web-server/pull/831) by [@joseluisq](https://github.com/joseluisq))
- **CIDR networks in trusted proxies.** `--trusted-proxies` accepts IPv4 and IPv6 CIDR networks such as `10.42.0.0/24` or `fd00::/64`, mixed with single addresses. A network with non-zero host bits fails at startup. In the library API, `trusted_proxies` now holds `TrustedProxy` values instead of `IpAddr`. ([#850](https://github.com/static-web-server/static-web-server/pull/850) by [@GabrielVarao](https://github.com/GabrielVarao))
- **Custom headers for the fallback page.** When the fallback page answers a request, `[[advanced.headers]]` rules also match the page's path under the root, so `source = "**/*.html"` applies to client-side routes such as `/content/42/apply`. ([#838](https://github.com/static-web-server/static-web-server/pull/838) by [@Mahan-Imanian](https://github.com/Mahan-Imanian))

### Changed

- **Breaking:** **OpenTelemetry field names in request log lines.** The default JSON and `pretty` `response` line and the `error_page` warning now use `http.request.method`, `url.path`, `url.query`, `http.response.status_code`, `client.address` and `network.peer.address` instead of `method`, `uri`, `status`, `remote_addr`, `x_real_ip` and `real_remote_ip`. The `response` line adds `http.response.body.size`, `duration` and `user_agent.original`. Methods outside the semantic conventions are logged as `_OTHER`. IPv4 clients of a dual-stack listener are logged as `a.b.c.d` instead of `::ffff:a.b.c.d`, also in `--access-log-format`. ([#840](https://github.com/static-web-server/static-web-server/pull/840) by [@frenzzy](https://github.com/frenzzy))
- **Breaking:** **Fallback page inside the root directory.** `--page-fallback` must resolve inside the root directory, after following `..` and symlinks, or SWS fails at startup. A path that doesn't exist still leaves the feature off. ([#837](https://github.com/static-web-server/static-web-server/pull/837) by [@Mahan-Imanian](https://github.com/Mahan-Imanian))
- **Shared content negotiation.** Markdown and image negotiation share one variant lookup. Markdown debug log lines now start with `negotiation:` and use the `static_web_server::negotiation` target. ([#852](https://github.com/static-web-server/static-web-server/pull/852) by [@joseluisq](https://github.com/joseluisq))
- **Dependency updates.** Updated several project dependencies. ([#859](https://github.com/static-web-server/static-web-server/pull/859) by [@joseluisq](https://github.com/joseluisq))

### Fixed

- **`HEAD` responses over HTTP/2.** `HEAD` responses no longer carry the file body, which HTTP/2 clients rejected with `PROTOCOL_ERROR`. `HEAD` ignores `Range` and gets the `200` headers of the whole file, and no longer counts toward `sws_http_response_bytes_total`. A directory named like an index file (`dir/index.html/`) answers `404`. ([#856](https://github.com/static-web-server/static-web-server/pull/856) by [@joseluisq](https://github.com/joseluisq))
- **HTTP/1.1 on `--http2` listeners.** Clients that negotiate `http/1.1` through ALPN, or send no ALPN, now get HTTP/1.1 responses instead of a closed connection. HTTP/2 without ALPN (prior knowledge) is no longer accepted over TLS. ([#857](https://github.com/static-web-server/static-web-server/pull/857) by [@joseluisq](https://github.com/joseluisq))
- **Builds with newer `rustls`.** SWS passes the crypto provider of the selected TLS feature to `rustls` explicitly, so builds against `rustls` 0.23.49 and later no longer fail on deprecation warnings. ([#858](https://github.com/static-web-server/static-web-server/pull/858) by [@joseluisq](https://github.com/joseluisq))

For more details see the [v3.0.0-beta.6 milestone][v300beta6-milestone] and the full changelog [v3.0.0-beta.5...v3.0.0-beta.6][v300beta6-diff].

## [v3.0.0-beta.5] - 2026-11-28

This beta adds W3C trace context to JSON log lines and shares one rule matcher between redirects, rewrites and custom headers, alongside trailing slash redirect and directory lookup fixes.

### Security

Published advisories, ordered by severity:

- **Redirect and rewrite rules bypassed with an equivalent request path (Moderate).** Another spelling of a path, such as `//a/b`, `/a/./b` or `/a%2Fb`, skipped the rules for `/a/b` and got the file. [GHSA-g9v4-w3mr-5x24](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-g9v4-w3mr-5x24) (reported by [@joseluisq](https://github.com/joseluisq))
- **Custom header rules skipped with an equivalent request path (Moderate).** Another spelling of a path, or another URL serving the same file, got the file without the headers of its `[[advanced.headers]]` rules. [GHSA-fxx3-grv2-2jq9](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-fxx3-grv2-2jq9) (reported by [@joseluisq](https://github.com/joseluisq))
- **Open redirect through redirect placeholders (Moderate).** A placeholder at the start of a redirect destination path, or before it, let the request choose the host of the `Location` header. [GHSA-4w6w-w4fp-c4rj](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-4w6w-w4fp-c4rj) (reported by [@joseluisq](https://github.com/joseluisq))
- **URL rules skipped for long request paths (Moderate).** Request paths longer than 8 KiB skipped every redirect and rewrite rule and were served as plain file requests. [GHSA-7pc4-pqgp-p457](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-7pc4-pqgp-p457) (reported by [@joseluisq](https://github.com/joseluisq))

### Added

- **Trace context in JSON logs.** Added `--log-trace-context` to write the `trace_id`, `span_id` and `trace_flags` of a valid `traceparent` request header as top-level fields of the request's JSON log lines, with environment variable and TOML support. It requires `--log-format=json`. ([#760](https://github.com/static-web-server/static-web-server/pull/760) by [@frenzzy](https://github.com/frenzzy))
- **Host-bound URL rewrites.** `[[advanced.rewrites]]` rules accept the `host` key of redirects. ([#833](https://github.com/static-web-server/static-web-server/pull/833) by [@joseluisq](https://github.com/joseluisq))

### Changed

- **Breaking:** **`redirect` removed from URL rewrites.** A rewrite with `redirect` now fails at startup. Move it to `[[advanced.redirects]]` with `kind`, where it runs before every rewrite. ([#833](https://github.com/static-web-server/static-web-server/pull/833) by [@joseluisq](https://github.com/joseluisq))
- **Breaking:** **Rule sources match the served path.** Redirect, rewrite and custom header sources and their captures now match the decoded request path without empty or `.` segments, so `//a/./b`, `/a%2Fb` and `/%61/b` all match `source = "/a/b"`. ASCII letter case is ignored on macOS and Windows. Sources written with `//`, a `.` segment or a needless escape no longer match. ([#833](https://github.com/static-web-server/static-web-server/pull/833), [#842](https://github.com/static-web-server/static-web-server/pull/842) by [@joseluisq](https://github.com/joseluisq))
- **Breaking:** **Stricter rule destinations and hosts.** Invalid or wildcard `host` values, destinations with characters a URI holds only percent-encoded (such as a space or `|`), placeholders before the destination path, and rewrite destinations that are neither a `/` path nor an absolute URI now fail at startup instead of answering `500`. ([#833](https://github.com/static-web-server/static-web-server/pull/833) by [@joseluisq](https://github.com/joseluisq))
- **Breaking:** **Character classes in rule sources.** A class that holds a character request paths spell encoded among other members, in a range or negated (`[a b]`, `[! ]`), or a `%`, now fails at startup with the alternation to use instead. ([#843](https://github.com/static-web-server/static-web-server/pull/843) by [@joseluisq](https://github.com/joseluisq))
- **Breaking:** **Files requested as directories.** A regular file requested with a trailing slash, such as `/app.js/`, now answers `404`. ([#833](https://github.com/static-web-server/static-web-server/pull/833) by [@joseluisq](https://github.com/joseluisq))
- **Breaking:** **Long paths with URL rules.** With redirects or rewrites configured, a request path longer than 8 KiB answers `414` instead of being served past the rules. ([#833](https://github.com/static-web-server/static-web-server/pull/833) by [@joseluisq](https://github.com/joseluisq))
- **Rule and virtual host matching.** Rule and virtual host `host` values ignore case, compare IPv6 addresses by value and match any port unless they name one. Redirects and rewrites append the request query after the destination's own query. ([#833](https://github.com/static-web-server/static-web-server/pull/833) by [@joseluisq](https://github.com/joseluisq))
- **Custom headers matched by the file served.** An `[[advanced.headers]]` entry also applies when its source matches the file that answers the request, so `/dir/` gets the headers of `/dir/index.html` and `/page` those of `/page.html`. ([#842](https://github.com/static-web-server/static-web-server/pull/842) by [@joseluisq](https://github.com/joseluisq))
- **Logging modules.** Moved the logging modules into `src/logger/`. Log targets keep their former paths, so log filters keep matching. ([#836](https://github.com/static-web-server/static-web-server/pull/836) by [@joseluisq](https://github.com/joseluisq))
- **Dependency updates.** Updated dependencies and removed an unused one. ([#844](https://github.com/static-web-server/static-web-server/pull/844) by [@joseluisq](https://github.com/joseluisq))

### Fixed

- **Trailing slash redirect with rewrites.** A rewrite to a directory now gets the `308` trailing slash redirect, pointing to the client's path when it rewrites to the same directory with a `/` appended. ([#748](https://github.com/static-web-server/static-web-server/pull/748) by [@TheBigUserOne](https://github.com/TheBigUserOne))
- **Custom header values.** A header given several values in an entry (`Link = ["<a>", "<b>"]`) now sends them all, and with `--redirect-trailing-slash=false` exact sources apply to index files again. ([#842](https://github.com/static-web-server/static-web-server/pull/842) by [@joseluisq](https://github.com/joseluisq))
- **Quoted characters in rule sources.** A character quoted with a backslash (`\[`) or as the only class member (`[ ]`) now matches it in request paths, and `$10` and up are no longer read as `$1` followed by a digit. ([#833](https://github.com/static-web-server/static-web-server/pull/833), [#843](https://github.com/static-web-server/static-web-server/pull/843) by [@joseluisq](https://github.com/joseluisq))
- **Files beside the root directory.** A root without an index file is listed again when a `<root>.html` file exists beside it, and markdown negotiation no longer looks up `<root>.md`. ([#843](https://github.com/static-web-server/static-web-server/pull/843) by [@joseluisq](https://github.com/joseluisq))

For more details see the [v3.0.0-beta.5 milestone][v300beta5-milestone] and the full changelog [v3.0.0-beta.4...v3.0.0-beta.5][v300beta5-diff].

## [v3.0.0-beta.4] - 2026-11-21

This beta adds an option to keep the default `::` host IPv6-only, alongside CORS, HTTPS redirect shutdown and macOS file name fixes. It also includes a security fix.

### Security

Published advisory:

- **Client-chosen address logged behind a trusted proxy (Low).** With `--log-forwarded-for` or `--log-x-real-ip`, a proxy that appends to these headers instead of overwriting them let the client choose the logged address. [GHSA-p6wf-jr4q-rhjj](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-p6wf-jr4q-rhjj) (reported by [@joseluisq](https://github.com/joseluisq))

### Added

- **IPv6-only default host.** Added `--ipv6-only` to bind the `::` host with `IPV6_V6ONLY` for the main and HTTPS redirect listeners, with environment variable and TOML support. The default `false` keeps the dual-stack behavior. Startup fails if the OS refuses it, or when it is combined with an IPv4 host, `--fd` or `--unix-socket`. ([#829](https://github.com/static-web-server/static-web-server/pull/829) by [@joseluisq](https://github.com/joseluisq))

### Changed

- **Module dependency cleanup.** Moved the request handler options and directory listing formats below the feature modules, so the handler and the modules it calls no longer depend on each other. ([#823](https://github.com/static-web-server/static-web-server/pull/823) by [@jaads](https://github.com/jaads))

### Fixed

- **Vary header with CORS.** With `--cors-allow-origins`, `Origin` is now appended to an existing `Vary` header instead of replacing it, so automatic directory listings keep `Vary: Accept` and shared caches no longer mix up HTML and JSON listings. ([#813](https://github.com/static-web-server/static-web-server/pull/813) by [@SAY-5](https://github.com/SAY-5))
- **HTTPS redirect shutdown on cancel.** Stopping SWS through a cancel signal, such as a Windows service stop, now also stops the `--https-redirect` listener. ([#820](https://github.com/static-web-server/static-web-server/pull/820) by [@joseluisq](https://github.com/joseluisq))
- **Tilde names in another Unicode form on macOS.** Files with a `~` in their name, such as `café~.txt`, no longer return `404` when requested in another Unicode normalization form on APFS, HFS+ and FAT volumes. ([#828](https://github.com/static-web-server/static-web-server/pull/828) by [@joseluisq](https://github.com/joseluisq))
- **Flaky tests.** Fixed timing-dependent failures in the idle timeout, connection limit and log capture tests, and checked that shutdown doesn't restart the idle timeout. ([#819](https://github.com/static-web-server/static-web-server/pull/819), [#825](https://github.com/static-web-server/static-web-server/pull/825), [#826](https://github.com/static-web-server/static-web-server/pull/826), [#827](https://github.com/static-web-server/static-web-server/pull/827) by [@joseluisq](https://github.com/joseluisq))

For more details see the [v3.0.0-beta.4 milestone][v300beta4-milestone] and the full changelog [v3.0.0-beta.3...v3.0.0-beta.4][v300beta4-diff].

## [v3.0.0-beta.3] - 2026-11-11

This beta adds Kubernetes-style health probes, configurable access logs, custom headers for early responses, connection and request header limits, alongside memory cache, compression and content negotiation fixes. It also includes security fixes.

### Security

Published advisories, ordered by severity:

- **Protected files disclosed to `OPTIONS` with the memory cache (High).** With `[advanced.memory-cache]`, unauthenticated `OPTIONS` requests could return protected files. [GHSA-f46q-99h3-m7gp](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-f46q-99h3-m7gp) (reported by [@joseluisq](https://github.com/joseluisq))
- **Unbounded metrics label cardinality (High).** With `--metrics`, the `Host` header and request method could create unlimited label values and exhaust memory. [GHSA-g423-pf8c-j4fw](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-g423-pf8c-j4fw) (reported by [@joseluisq](https://github.com/joseluisq))
- **Protected paths revealed to `OPTIONS` (Moderate).** With `--basic-auth`, unauthenticated `OPTIONS` requests revealed whether a path exists. [GHSA-fm32-72mc-qrfg](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-fm32-72mc-qrfg) (reported by [@joseluisq](https://github.com/joseluisq))
- **Hidden files served through 8.3 short names (Moderate).** On NTFS and FAT volumes, hidden files could be served through 8.3 short-name aliases such as `GIT~1`. [GHSA-6j8m-4pp3-m5v9](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-6j8m-4pp3-m5v9) (reported by [@Hama1cco](https://github.com/Hama1cco))
- **No limit on HTTP/1 request header size (Low).** Only Hyper's read buffer bounded request headers, so each connection could make the server buffer about 400 KB. [GHSA-6hf7-c27r-5x8p](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-6hf7-c27r-5x8p) (reported by [@joseluisq](https://github.com/joseluisq))
- **HSTS with `preload` sent over plain HTTP (Low).** With the default `--security-headers`, `Strict-Transport-Security` with `includeSubDomains; preload` was also sent on plain HTTP responses. [GHSA-m369-45p8-pg8r](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-m369-45p8-pg8r) (reported by [@joseluisq](https://github.com/joseluisq))
- **Forwarded client address trusted from any client (Low).** With `--log-forwarded-for` or `--log-x-real-ip` and no `--trusted-proxies`, any client could choose the logged address. [GHSA-fhwj-gwjw-43fj](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-fhwj-gwjw-43fj) (reported by [@joseluisq](https://github.com/joseluisq))
- **`Content-Encoding` on bodiless responses (Low).** Dynamic compression added `Content-Encoding` to `304`, `412`, `416` and `308` responses, which could mislabel shared-cache entries. [GHSA-4q2p-cw9r-mwxm](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-4q2p-cw9r-mwxm) (reported by [@joseluisq](https://github.com/joseluisq))

### Added

- **Configurable access log format.** Added `--access-log-format` to log one line per request from `%{token}` placeholders such as `%{remote_addr}`, `%{status}`, `%{bytes}` and `%{duration}`, with environment variable and TOML support. An invalid format fails at startup. ([#785](https://github.com/static-web-server/static-web-server/pull/785) by [@frenzzy](https://github.com/frenzzy) and [@chrissnell](https://github.com/chrissnell))
- **Access log line on body completion.** The access log line is now written once the response body finishes, so `%{bytes}` counts the bytes sent, including on-the-fly compression, and `%{duration}` covers the whole transfer. Aborted downloads log the bytes sent so far. ([#795](https://github.com/static-web-server/static-web-server/pull/795) by [@joseluisq](https://github.com/joseluisq))
- **Custom headers for early responses.** Added an optional `scope` to `[[advanced.headers]]` rules. `scope = "all"` also applies headers to responses returned before the static file handler, such as redirects, `405`, health probes, metrics, Basic auth challenges and the maintenance page. The default `scope = "files"` keeps the current behavior. ([#784](https://github.com/static-web-server/static-web-server/pull/784) by [@frenzzy](https://github.com/frenzzy))
- **Connection limit.** Added `--max-connections` to limit the connections served at the same time across all listeners. New connections wait for a free slot instead of being rejected. The default `0` keeps connections unlimited. Connections closed by the idle or request header timeout are now logged at `debug`. ([#799](https://github.com/static-web-server/static-web-server/pull/799) by [@joseluisq](https://github.com/joseluisq))
- **Request header size limit.** Added `--max-header-size` to limit the size of request headers in bytes, `16384` by default, with environment variable and TOML support. For HTTP/1 it includes the request line, for HTTP/2 it applies to the header list. Larger requests get `431 Request Header Fields Too Large`, and a value of `0` fails at startup. (by [@joseluisq](https://github.com/joseluisq))
- **Readiness check for the root directory.** `/readyz` now returns `503` while the `--root` directory is missing or not a directory, for example on an unmounted volume, while `/livez` stays `200`. ([#793](https://github.com/static-web-server/static-web-server/pull/793) by [@joseluisq](https://github.com/joseluisq))

### Changed

- **Breaking:** **Kubernetes-style health probes.** `--health` now serves `/livez` (liveness) and `/readyz` (readiness) instead of `/health`. `/readyz` returns `503` once a shutdown signal arrives so load balancers can drain connections during `--grace-period`. ([#751](https://github.com/static-web-server/static-web-server/pull/751) by [@TheBigUserOne](https://github.com/TheBigUserOne))
- **Breaking:** **Dual-stack default host.** The default `--host ::` now accepts IPv4 connections too on Windows, FreeBSD and Linux with `net.ipv6.bindv6only=1`, matching Linux and macOS. SWS fails to start if another service already listens on `0.0.0.0` with the same port, and logs a warning where the OS refuses dual-stack sockets. ([#804](https://github.com/static-web-server/static-web-server/pull/804) by [@joseluisq](https://github.com/joseluisq))
- **Breaking:** **HSTS only over TLS.** `Strict-Transport-Security` is now sent only when `--tls` is enabled, as RFC 6797 requires, and its value no longer includes `preload`. Behind a TLS-terminating proxy, add the header at the proxy or with an `[[advanced.headers]]` rule. (by [@joseluisq](https://github.com/joseluisq))
- **Breaking:** **Proxy headers require trusted proxies.** `--log-x-real-ip`, `--log-forwarded-for` and the `%{x_real_ip}` and `%{forwarded_for}` access log tokens now use the headers only for requests from `--trusted-proxies`, which trusts no proxy by default. SWS warns at startup when these headers are set to be logged without trusted proxies or on a Unix socket. (by [@joseluisq](https://github.com/joseluisq))
- **Metrics label values.** Request metrics now label the host with the matching `[advanced.virtual-hosts]` name, without the port, or `other` when none matches, and the method as `GET`, `HEAD`, `OPTIONS` or `other`. (by [@joseluisq](https://github.com/joseluisq))
- **One log line per request.** Without `--access-log-format`, each request now logs a single `response` line with its `status` after the response, replacing the `incoming request` line. Health probes stay at the `debug` level. ([#786](https://github.com/static-web-server/static-web-server/pull/786) by [@frenzzy](https://github.com/frenzzy) and [@TheBigUserOne](https://github.com/TheBigUserOne))
- **Health probes excluded from metrics.** `/livez` and `/readyz` requests no longer count toward the `sws_http_*` request metrics. ([#792](https://github.com/static-web-server/static-web-server/pull/792) by [@joseluisq](https://github.com/joseluisq))
- **Dependency updates.** Updated dependencies and made `chrono` optional again (`directory-listing`), reducing the `--no-default-features` binary by about 33 KB. ([#795](https://github.com/static-web-server/static-web-server/pull/795), [#806](https://github.com/static-web-server/static-web-server/pull/806) by [@joseluisq](https://github.com/joseluisq))
- **Docker base image updates.** Updated Alpine images to `3.24.4`. ([#801](https://github.com/static-web-server/static-web-server/pull/801) by [@joseluisq](https://github.com/joseluisq))
- **AI-assisted contributor guidance.** Improved the project skill files for AI-assisted tools. ([#800](https://github.com/static-web-server/static-web-server/pull/800) by [@joseluisq](https://github.com/joseluisq))

### Fixed

- **Memory cache with directory requests.** With `[advanced.memory-cache]`, directory listings, other `--index-files` entries and `<dir>.html` siblings no longer return `404`. Cached directory lookups now follow the `--index-files` order. ([#802](https://github.com/static-web-server/static-web-server/pull/802) by [@joseluisq](https://github.com/joseluisq))
- **Content-Length for pre-compressed variants.** Pre-compressed files served from disk now include their `Content-Length`, also for byte ranges and `HEAD` requests, and count toward `sws_http_response_bytes_total`. ([#803](https://github.com/static-web-server/static-web-server/pull/803) by [@joseluisq](https://github.com/joseluisq))
- **Fallback page for missing assets.** `--page-fallback` no longer replaces `404` responses for paths with a known non-HTML extension, such as `/favicon.ico`, unless the `Accept` header asks for HTML. Client-side routes and browser navigations still get the fallback page. ([#787](https://github.com/static-web-server/static-web-server/pull/787) by [@jadhavgaurav](https://github.com/jadhavgaurav))
- **Vary header with markdown negotiation.** With `--accept-markdown`, HTML and markdown responses now include `Vary: Accept`, and existing `Vary: Accept-Encoding` values no longer prevent adding it. ([#789](https://github.com/static-web-server/static-web-server/pull/789) by [@davlgd](https://github.com/davlgd))
- **Vary header on directory listings.** With `--accept-markdown`, directory listings in any format now include `Vary: Accept`, so shared caches keep JSON listings and markdown responses apart. ([#798](https://github.com/static-web-server/static-web-server/pull/798) by [@joseluisq](https://github.com/joseluisq))
- **Access log filtering and CONNECT targets.** The access log is built only when its log level is enabled, and `%{uri}` logs the authority of `CONNECT` requests instead of `/`. ([#794](https://github.com/static-web-server/static-web-server/pull/794) by [@joseluisq](https://github.com/joseluisq))
- **Compression headers on empty responses.** On-the-fly compression no longer sets `Content-Encoding` on `1xx`, `204`, `304` or empty responses, and pre-compressed files set it only on successful responses. HTTP/2 clients no longer reject `304` responses with compression enabled. (by [@joseluisq](https://github.com/joseluisq))
- **Explicit security headers setting.** `--security-headers=false` is now respected together with `--tls`, and a config file without `security-headers` no longer turns the headers back on. (by [@joseluisq](https://github.com/joseluisq))
- **IPv4 trusted proxies on dual-stack listeners.** IPv4 `--trusted-proxies` entries now match clients connecting through the default `::` host, which appear as IPv4-mapped IPv6 addresses. (by [@joseluisq](https://github.com/joseluisq))

For more details see the [v3.0.0-beta.3 milestone][v300beta3-milestone] and the full changelog [v3.0.0-beta.2...v3.0.0-beta.3][v300beta3-diff].

## [v3.0.0-beta.2] - 2026-10-18

This beta adds browser launch, status-based custom headers and automatic directory listing formats, alongside compression fixes and container image updates. It also includes security fixes.

### Security

Published advisories, ordered by severity:

- **Idle and stalled connections never closed (High).** Any client could hold connections open without sending or reading data, until the server ran out of file descriptors. [GHSA-2fch-9x9r-mxmv](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-2fch-9x9r-mxmv) (reported by [@spantaleev](https://github.com/spantaleev))
- **Pre-compressed file symlinks followed outside the root (Moderate).** A symlink at a pre-compressed variant, an index file or a directory's `.html` sibling could expose files outside the root, or bypass `--follow-symlinks=false`. [GHSA-966j-8jgr-656v](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-966j-8jgr-656v) (reported by [@joseluisq](https://github.com/joseluisq))
- **Directory archive followed symlinks outside the root (Moderate).** With `--directory-listing-download` and `--follow-symlinks`, a symlinked directory put files from outside the root into the archive. [GHSA-3p6p-6r38-h33v](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-3p6p-6r38-h33v) (reported by [@T3pp31](https://github.com/T3pp31))
- **Memory cache served pre-compressed bytes without `Content-Encoding` (Moderate).** With `--compression-static` and `[advanced.memory-cache]`, one request could make the cache serve compressed bytes to every later client as if they were plain. [GHSA-67fg-g42f-773c](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-67fg-g42f-773c) (reported by [@frenzzy](https://github.com/frenzzy))

### Added

- **Open the browser on startup.** Added `--open` to launch the server URL in the default browser and `--open-path` to choose the URL path, with environment variable and TOML support. ([#747](https://github.com/static-web-server/static-web-server/pull/747) by [@shuaixr](https://github.com/shuaixr))
- **Custom headers filtered by response status.** Added an optional `status` list to `[[advanced.headers]]` rules so headers can apply only to selected HTTP status codes. ([#758](https://github.com/static-web-server/static-web-server/pull/758) by [@frenzzy](https://github.com/frenzzy))
- **Automatic directory listing format.** Added `--directory-listing-format=auto` to choose HTML or JSON using the request's `Accept` header and add `Vary: Accept` for caches. ([#738](https://github.com/static-web-server/static-web-server/pull/738) by [@aniketch07](https://github.com/aniketch07))
- **Continuous performance tracking.** Added CodSpeed integration to measure benchmarks in CI while preserving standalone `cargo bench` support. ([#736](https://github.com/static-web-server/static-web-server/pull/736) by [@codspeed\[bot\]](https://github.com/apps/codspeed))
- **Additional header benchmarks.** Added benchmarks for security header injection and `Accept-Encoding` negotiation, and enabled measurement of the `is_allowed` benchmark. ([#736](https://github.com/static-web-server/static-web-server/pull/736) by [@codspeed\[bot\]](https://github.com/apps/codspeed))

### Changed

- **Breaking:** **New default port.** Changed the server and HTTPS redirect listener defaults from `8787` to `8080`, with Docker exposed ports updated to match. ([#733](https://github.com/static-web-server/static-web-server/pull/733) by [@w3lld1](https://github.com/w3lld1))
- **Breaking:** **New default root directory.** SWS now serves the current directory (`.` instead of `./public`) by default. ([#733](https://github.com/static-web-server/static-web-server/pull/733) by [@w3lld1](https://github.com/w3lld1))
- **Dependency updates.** Updated dependencies and switched directory archive generation to `async-tar`'s native Tokio support, removing the async I/O compatibility adapter. ([#753](https://github.com/static-web-server/static-web-server/pull/753), [#780](https://github.com/static-web-server/static-web-server/pull/780) by [@joseluisq](https://github.com/joseluisq))
- **Docker base image updates.** Updated Alpine images to `3.23.6` and Debian images to `13.7-slim`, including FIPS and development variants. ([#776](https://github.com/static-web-server/static-web-server/pull/776) by [@joseluisq](https://github.com/joseluisq))
- **AI-assisted contributor guidance.** Updated `AGENTS.md` and project skills with clearer architecture, configuration, testing and review instructions. ([#775](https://github.com/static-web-server/static-web-server/pull/775) by [@joseluisq](https://github.com/joseluisq))

### Fixed

- **Pre-compressed gzip selection.** Serve `.gz` files only for clients accepting `gzip`, avoiding gzip data incorrectly labeled as `deflate`. ([#762](https://github.com/static-web-server/static-web-server/pull/762) by [@frenzzy](https://github.com/frenzzy))
- **Deflate response format.** On-the-fly `deflate` compression now uses the required zlib format so clients can decode responses correctly. ([#764](https://github.com/static-web-server/static-web-server/pull/764) by [@frenzzy](https://github.com/frenzzy))
- **Partial-content compression.** Skip on-the-fly compression for `206` responses and responses with `Content-Range` so byte ranges remain valid for partial and resumed downloads. ([#768](https://github.com/static-web-server/static-web-server/pull/768) by [@frenzzy](https://github.com/frenzzy))
- **Gzip feature mapping.** Corrected the `compression-gzip` feature to enable the gzip codec instead of deflate. ([#769](https://github.com/static-web-server/static-web-server/pull/769) by [@frenzzy](https://github.com/frenzzy))
- **Compression headers for HEAD requests.** `HEAD` responses now report the same compression headers as `GET`, omitting the uncompressed `Content-Length` when compression is selected. ([#770](https://github.com/static-web-server/static-web-server/pull/770) by [@frenzzy](https://github.com/frenzzy))
- **Zero-quality content preferences.** Exclude `q=0` entries from `Accept-Encoding` and `Accept` negotiation instead of treating them as low-priority choices. ([#778](https://github.com/static-web-server/static-web-server/pull/778) by [@joseluisq](https://github.com/joseluisq))
- **Cache-control for error responses.** File-type cache lifetimes now apply only to `2xx` and `304` responses; other static-file responses use `no-cache` to avoid caching missing assets for a year. ([#757](https://github.com/static-web-server/static-web-server/pull/757) by [@frenzzy](https://github.com/frenzzy))
- **Recursive Rewrite and Redirect matching.** Restored `{**}` capture groups matching nested paths so rules using `$1` work across multiple path segments. ([#734](https://github.com/static-web-server/static-web-server/pull/734) by [@hdimer](https://github.com/hdimer))
- **Header quality-value precision.** Fixed rounding of three-decimal `q` values and capped values at `1` to preserve the correct order during content negotiation. ([#739](https://github.com/static-web-server/static-web-server/pull/739) by [@joseluisq](https://github.com/joseluisq))
- **Fallback page logging.** Suppressed `404` warnings for `GET` requests served by the configured fallback page while keeping warnings for responses that remain errors. ([#737](https://github.com/static-web-server/static-web-server/pull/737) by [@yhuikzdtguioaert](https://github.com/yhuikzdtguioaert))
- **Benchmark dependency fix.** Updated the benchmark crate's SWS dependency to resolve against `v3.0.0-beta.1`. ([#736](https://github.com/static-web-server/static-web-server/pull/736) by [@codspeed\[bot\]](https://github.com/apps/codspeed))
- **NetBSD cross-build fix.** Replaced the unavailable NetBSD 9.4 base archive with the 9.5 archive from NetBSD's CDN and added an archive-host fallback in `Cross.toml`. ([#743](https://github.com/static-web-server/static-web-server/pull/743) by [@joseluisq](https://github.com/joseluisq))

For more details see the [v3.0.0-beta.2 milestone][v300beta2-milestone] and the full changelog [v3.0.0-beta.1...v3.0.0-beta.2][v300beta2-diff].

## [v3.0.0-beta.1] - 2026-07-21

We are excited to announce our first `v3.0.0-beta.1` release for the upcoming major `v3.0.0` which is a significant milestone in the evolution of **SWS** bringing new features, performance improvements, security hardening, among other enhancements.

The release upgrades the HTTP stack to the latest [Hyper v1](https://seanmonstar.com/blog/hyper-v1/), introduces new features like weak ETag validation, structured JSON logging and file logging, stabilizes the in-memory cache, provides FIPS-capable TLS binary support and delivers significant performance and security hardening across all modules. Also, SWS defaults are now more secure out of the box.

Feel free to test this beta release. More betas will follow toward the major `v3.0.0`. Please report any issues or suggestions on the [GitHub Issues](https://github.com/static-web-server/static-web-server/issues).
Your feedback and contributions are appreciated.

Visit our updated website at [static-web-server.net](https://static-web-server.net) for more information, documentation, and examples. Also the [v2 to v3 migration guide](https://static-web-server.net/v3/migration-guide.html).

### Security

- **Markdown content negotiation security hardening.** Added security policies for the markdown content negotiation module in a similar way to the static files module. ([#719](https://github.com/static-web-server/static-web-server/pull/719)) [GHSA-4wf2-76p9-xrmx](https://github.com/static-web-server/static-web-server/security/advisories/GHSA-4wf2-76p9-xrmx) (reported by [@T3pp31](https://github.com/T3pp31))

### Added

- **Weak ETag support via `--etag` option.** Enables browser and CDN revalidation with `If-None-Match` / `If-Match` / `If-Range` support per RFC 7232. Returns `304 Not Modified` for unchanged resources. Integrates with cache-control headers and the in-memory cache. ([#679](https://github.com/static-web-server/static-web-server/pull/679))
- **Structured JSON logging via `--log-format` option.** Logs are now emitted as single-line JSON by default (`--log-format json`). A `--log-format pretty` mode is available for human-readable development output. ([#680](https://github.com/static-web-server/static-web-server/pull/680))
- **File logging via `--log-file` option.** Streams log records to a file on disk in addition to stderr. Uses a non-blocking background writer thread so the request path is never blocked by disk I/O. ([#682](https://github.com/static-web-server/static-web-server/pull/682))
- **Minimum size threshold for dynamic compression.** Responses smaller than `200` bytes bypass dynamic compression, avoiding CPU overhead on tiny payloads. ([#661](https://github.com/static-web-server/static-web-server/pull/661))
- **Backported default text-charset and FIPS 140-validated cryptography features** to the `v3`. ([#658](https://github.com/static-web-server/static-web-server/pull/658))
- **New `--use-relative-root` option.** To instruct SWS to skip the canonicalization of the webroot (`--root`) at startup time and instead, to resolve the webroot at request time (e.g. symlink webroot). ([#717](https://github.com/static-web-server/static-web-server/pull/717))
- **LLM-optimized project files for AI-assisted coding.** Added several LLM-specialized files for working with AI assistants (agents). The `CONTRIBUTORS.md` file has been updated to include a new section for AI-assisted coding contributions. ([#708](https://github.com/static-web-server/static-web-server/pull/708))
- **Increased test cases** for conditional headers, error pages, helpers, HTTP extensions, HTTPS redirect, response handling, and security headers modules. ([#648](https://github.com/static-web-server/static-web-server/pull/648))
- **Improved test coverage** across hardening, byte-range, directory listing, compression, ETag, and TLS modules.

### Changed

- **Breaking:** **Hyper v1 upgrade.** The HTTP stack is now built on Hyper v1, `http` v1 and `http-body-util` crates. Response body handling and server connection wiring have been updated accordingly. ([#647](https://github.com/static-web-server/static-web-server/pull/647))
- **Breaking:** **TLS separated from HTTP/2.** Replaced `--http2`, `--http2-tls-cert` and `--http2-tls-key` with `--tls`, `--tls-cert`, `--tls-key` and a standalone `--http2` flag. SWS now supports HTTP/1, HTTP/1+TLS and HTTP/2+TLS server modes. ([#650](https://github.com/static-web-server/static-web-server/pull/650))
- **Breaking:** **New server defaults.** Default port changed from `80` to `8787` (unprivileged). `--compression-static` and `--security-headers` are now enabled by default. `Cache-Control` defaults to `no-cache` for HTML/JSON and applies 1-year `max-age` only to immutable static assets. New `Referrer-Policy: strict-origin-when-cross-origin` security header. ([#660](https://github.com/static-web-server/static-web-server/pull/660))
- **Breaking:** **Default port consistency across all references.** Updated all Dockerfiles and CLI defaults to consistently reference the new default port `8787`. ([#720](https://github.com/static-web-server/static-web-server/pull/720))
- **Stabilized In-memory Cache.** The experimental in-memory cache advanced feature is now stable. Supports TTL, TTI, LFU admission, LRU eviction, configurable capacity and max file size. Adds `X-Cache` header on cache hits. Byte-range requests are excluded from caching. ([#665](https://github.com/static-web-server/static-web-server/pull/665))
- **Static compression independent of dynamic compression.** The `--compression-static` feature no longer depends on the dynamic compression feature flag and can be used standalone. ([#662](https://github.com/static-web-server/static-web-server/pull/662))
- **Several optimizations across In-memory cache, URL rewrites/redirects, CORS, security and cache-control headers**: such as precompiled *AhoCorasick* automata for placeholder replacement, static `HeaderValue` constants instead of per-response construction, cached CORS validation results, and optimized `Accept-Encoding` quality-value parsing. ([#652](https://github.com/static-web-server/static-web-server/pull/652))
- **Several optimizations for file metadata, static file probes, content-type resolution, and root path canonicalization**. ([#666](https://github.com/static-web-server/static-web-server/pull/666))
- **Directory listing** performance improved with better allocation patterns and reduced per-entry overhead. ([#667](https://github.com/static-web-server/static-web-server/pull/667))
- **Server module restructured** from a single `server.rs` into sub-modules (`http1`, `http1_tls`, `http2`, `redirect`, `listener`, `opts`) for better maintainability. ([#649](https://github.com/static-web-server/static-web-server/pull/649))
- **Extensions-related code restructured** for cleaner module boundaries. ([#664](https://github.com/static-web-server/static-web-server/pull/664))
- **Directory listing download module restructured.** ([#670](https://github.com/static-web-server/static-web-server/pull/670))
- **Updated documentation website** to reflect options, usage and examples, new features, and others. See [static-web-server.net](https://static-web-server.net).

### Removed

- **Breaking:** **Removed `--disable-symlinks` and `--ignore-hidden-files`.** Replaced them with `--follow-symlinks` and `--include-hidden` respectively, both defaulting to `false` (disabled). ([#671](https://github.com/static-web-server/static-web-server/pull/671))

### Fixed

- **Several fixes and improvements** due to Hyper v1 upgrade like (Delayed graceful shutdown [#335](https://github.com/static-web-server/static-web-server/issues/335)) and others. See [Hyper v1 release notes](https://github.com/hyperium/hyper/releases/tag/v1.0.0) for more details.
- **Byte-range suffix detection and normalization** improved with additional edge-case handling. ([#669](https://github.com/static-web-server/static-web-server/pull/669))
- **Windows Ctrl+C deadlock** fixed : Resolved a deadlock chain in the graceful-shutdown signal handling on Windows (v3 only). ([#650](https://github.com/static-web-server/static-web-server/pull/650))
- **URL redirects now preserve the client's query string.** Redirect rules append the original query string to the destination URL in an Apache `QSA` (Query String Append) fashion. Query strings on the client request are no longer silently discarded during redirect processing. ([#709](https://github.com/static-web-server/static-web-server/pull/709))
- **Metrics endpoint authentication reorder.** The metrics endpoint check now runs before CORS pre-processing in the request pipeline, ensuring that basic authentication is properly enforced on the `/metrics` endpoint when both features are enabled. ([#718](https://github.com/static-web-server/static-web-server/pull/718)) (reported by [@T3pp31](https://github.com/T3pp31))
- **Pre-compressed variant body truncation.** When compression-static served a pre-compressed variant, the response body was incorrectly sized using the *original* file's metadata. ([#722](https://github.com/static-web-server/static-web-server/pull/722))
- **Removed several potential production panics**, improved error propagation, and increased robustness across multiple modules. ([#668](https://github.com/static-web-server/static-web-server/pull/668))
- **Fixed documentation directory related tests** following the relocation of documentation governance files (`CODE_OF_CONDUCT.md`, `CODE_STYLE.md`, `COMMITS.md`, `PULL_REQUESTS.md`) from the repository root into the `docs/` directory. ([#707](https://github.com/static-web-server/static-web-server/pull/707))

[unreleased]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.7...HEAD
[v3.0.0-beta.7]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.6...v3.0.0-beta.7
[v3.0.0-beta.6]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.5...v3.0.0-beta.6
[v3.0.0-beta.5]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.4...v3.0.0-beta.5
[v3.0.0-beta.4]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.3...v3.0.0-beta.4
[v3.0.0-beta.3]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.2...v3.0.0-beta.3
[v3.0.0-beta.2]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.1...v3.0.0-beta.2
[v3.0.0-beta.1]: https://github.com/static-web-server/static-web-server/releases/tag/v3.0.0-beta.1
[v300beta2-diff]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.1...v3.0.0-beta.2
[v300beta2-milestone]: https://github.com/static-web-server/static-web-server/milestone/42?closed=1
[v300beta3-diff]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.2...v3.0.0-beta.3
[v300beta3-milestone]: https://github.com/static-web-server/static-web-server/milestone/43?closed=1
[v300beta4-diff]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.3...v3.0.0-beta.4
[v300beta4-milestone]: https://github.com/static-web-server/static-web-server/milestone/46?closed=1
[v300beta5-diff]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.4...v3.0.0-beta.5
[v300beta5-milestone]: https://github.com/static-web-server/static-web-server/milestone/47?closed=1
[v300beta6-diff]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.5...v3.0.0-beta.6
[v300beta6-milestone]: https://github.com/static-web-server/static-web-server/milestone/48?closed=1
[v300beta7-diff]: https://github.com/static-web-server/static-web-server/compare/v3.0.0-beta.6...v3.0.0-beta.7
[v300beta7-milestone]: https://github.com/static-web-server/static-web-server/milestone/50?closed=1

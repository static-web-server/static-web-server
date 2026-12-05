// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Content negotiation between variants of a file.
//!
//! A variant is another representation of a file, stored under the same root:
//! `photo.jpg.avif` is an AVIF variant of `photo.jpg`, and `guide.html.md` a
//! markdown variant of `guide.html`. Each kind of negotiation decides from a
//! request header which variants the client accepts and lists their paths,
//! most wanted first. [`try_variant_uri`] picks the first of them found on
//! disk and returns the URI path that the static-files handler serves instead
//! of the requested one.
//!
//! [`try_suffixed_variant_uri`] lists the variants named after their original
//! with a suffix appended (`file.ext.<suffix>`), for the kinds that rank
//! suffixes.

pub(crate) mod image;
pub(crate) mod markdown;

use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use std::path::{Component, Path, PathBuf};

use crate::fs::meta::{sibling_name, try_metadata};
use crate::fs::path::{PathExt, names_dir, sanitize_path};

/// Escape set used when converting a resolved file path back into a URI path.
///
/// The returned URI is percent-decoded again by `sanitize_path` in the
/// static-files handler, so `%` must be escaped to keep the encode/decode
/// round-trip lossless for file names that contain it.
const URI_PATH_ESCAPE: &AsciiSet = &CONTROLS.add(b'%');

/// Returns the URI path of the first of `candidates` that is a file on disk.
///
/// `candidates` are the variant paths that a kind of negotiation accepts for
/// a request, most wanted first, built on the request path as resolved by
/// `sanitize_path`. The URI path returned is the path of the variant found,
/// relative to `base_path`. `None` when no candidate can be served.
///
/// # Security
///
/// A candidate is only looked up on disk when it is `base_path` followed by
/// plain names, so no lookup leaves the root, not even for a file beside it,
/// and when the hidden-file policy allows it. The variant found must not go
/// through an 8.3 short-name alias either, unless `include_hidden` is set.
///
/// The symlink policy is not enforced here: the static-files handler
/// sanitizes the URI path returned and applies the containment, symlink and
/// hidden-file checks again before serving it.
pub(crate) fn try_variant_uri(
    base_path: &Path,
    include_hidden: bool,
    candidates: impl IntoIterator<Item = PathBuf>,
) -> Option<String> {
    let variant_path = candidates
        .into_iter()
        .find(|path| is_allowed(path, base_path, include_hidden) && is_file(path))?;
    let relative = strip_base(&variant_path, base_path)?;

    // 8.3 short-name aliases such as `GIT~1` are checked on the variant found:
    // the requested path may have no entry of its own (`/guide~v2` for
    // `guide~v2.md`). A failed check counts as an alias.
    if !include_hidden
        && relative
            .contains_short_name_alias(base_path)
            .unwrap_or(true)
    {
        tracing::debug!("negotiation: skipping short-name alias {:?}", relative);
        return None;
    }
    tracing::debug!("negotiation: found variant {:?}", variant_path);

    uri_path_from(relative)
}

/// Returns the URI path of the first variant of the file at `uri_path`
/// found on disk, trying `suffixes` in order: `photo.jpg.avif` for the suffix
/// `avif` of `/photo.jpg`.
///
/// The original is what every other client gets, so a variant is only served
/// when its original is a file. `None` as well when the path names a directory
/// (`/photo.jpg/`, for which the file layer serves no file either) or the
/// root, and for every case of [`try_variant_uri`].
///
/// A suffix that is not made of ASCII letters, digits and `-` only is
/// skipped, which keeps a suffix taken from a request header from adding a
/// path component.
pub(crate) fn try_suffixed_variant_uri<'a>(
    base_path: &Path,
    uri_path: &str,
    include_hidden: bool,
    suffixes: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
    // The original is not served for such a path, so neither is a variant
    if names_dir(uri_path) {
        return None;
    }

    // SECURITY: percent-decode and strip traversal components before
    // touching the filesystem.
    let file_path = sanitize_path(base_path, uri_path).ok()?;
    let name = sibling_name(&file_path, base_path)?;
    let candidates = suffixes
        .into_iter()
        .filter(|suffix| is_valid_suffix(suffix))
        .map(|suffix| {
            let mut variant_name = name.to_os_string();
            variant_name.push(".");
            variant_name.push(suffix);
            file_path.with_file_name(variant_name)
        });

    let variant_uri = try_variant_uri(base_path, include_hidden, candidates)?;
    if !is_file(&file_path) {
        tracing::debug!(
            "negotiation: skipping variant of missing original {:?}",
            file_path
        );
        return None;
    }
    Some(variant_uri)
}

/// Converts a file path relative to the web root into a URI path that
/// `sanitize_path` resolves back to the same file.
///
/// Components are joined with `/` whatever the platform separator. `None`
/// when the path is empty or has a component other than a plain name.
fn uri_path_from(relative: &Path) -> Option<String> {
    let mut uri_path = String::with_capacity(relative.as_os_str().len() + 1);
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        uri_path.push('/');
        uri_path.extend(utf8_percent_encode(name.to_str()?, URI_PATH_ESCAPE));
    }
    (!uri_path.is_empty()).then_some(uri_path)
}

/// Whether a candidate may be looked up on disk: it lies under `base_path`
/// (see [`strip_base`]) and has no dotfile component, unless `include_hidden`
/// is set.
fn is_allowed(path: &Path, base_path: &Path, include_hidden: bool) -> bool {
    let Some(relative) = strip_base(path, base_path) else {
        tracing::debug!("negotiation: skipping path outside the root {:?}", path);
        return false;
    };
    if !include_hidden && relative.is_hidden() {
        tracing::debug!("negotiation: skipping hidden path {:?}", relative);
        return false;
    }
    true
}

/// Returns `path` relative to `base_path` when it is `base_path` followed by
/// plain names only: at least one, and no `..` that could leave the root.
fn strip_base<'a>(path: &'a Path, base_path: &Path) -> Option<&'a Path> {
    let relative = path.strip_prefix(base_path).ok()?;
    let mut names = relative.components().peekable();
    names.peek()?;
    names
        .all(|name| matches!(name, Component::Normal(_)))
        .then_some(relative)
}

/// Whether a suffix is made of ASCII letters, digits and `-` only.
#[inline]
fn is_valid_suffix(suffix: &str) -> bool {
    !suffix.is_empty()
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Whether the path is a file on disk.
#[inline]
fn is_file(path: &Path) -> bool {
    matches!(try_metadata(path), Ok((_, false)))
}

// Property-based regression test for `try_suffixed_variant_uri`: whatever the request
// tail, a returned URI path re-sanitizes to a file inside `base`.
#[cfg(test)]
mod prop_tests {
    use super::{sanitize_path, try_suffixed_variant_uri};
    use proptest::prelude::*;
    use std::path::PathBuf;

    fn variant_root() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let base = root.join("public");
        std::fs::create_dir_all(base.join("a")).unwrap();
        for name in ["a.jpg", "a.jpg.webp", "a/a.jpg", "a/a.jpg.webp"] {
            std::fs::write(base.join(name), name).unwrap();
        }
        std::fs::write(root.join("a.jpg"), "outside").unwrap();
        std::fs::write(root.join("a.jpg.webp"), "outside").unwrap();
        std::fs::write(root.join("public.webp"), "outside").unwrap();
        (tmp, base)
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 256, ..ProptestConfig::default()
        })]

        #[test]
        fn prop_variant_uri_resolves_inside_base(
            tail in proptest::collection::vec(
                prop_oneof![
                    Just("../".to_string()),
                    Just("..\\".to_string()),
                    Just("%2e%2e/".to_string()),
                    Just("%2F".to_string()),
                    Just("./".to_string()),
                    Just("/".to_string()),
                    Just("a".to_string()),
                    Just("a.jpg".to_string()),
                    "[a-zA-Z0-9_.%-]{1,6}".prop_map(String::from),
                ],
                0..12,
            )
        ) {
            let (_tmp, base) = variant_root();
            let uri_path = format!("/{}", tail.concat());
            if let Some(result) = try_suffixed_variant_uri(&base, &uri_path, false, ["webp"]) {
                let resolved = sanitize_path(&base, &result).expect("returned URI must re-sanitize");
                prop_assert!(resolved.starts_with(&base), "{resolved:?}");
                prop_assert!(resolved.is_file(), "{resolved:?}");
                prop_assert_eq!(std::fs::read_to_string(&resolved).unwrap(), resolved.strip_prefix(&base).unwrap().to_str().unwrap().replace('\\', "/"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A web root with `photo.jpg` and both of its variants, `logo.png` and
    /// its WebP variant, an orphan `orphan.gif.webp`, and an `index.html` with
    /// a French variant.
    fn variant_root() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        for name in [
            "photo.jpg",
            "photo.jpg.avif",
            "photo.jpg.webp",
            "logo.png",
            "logo.png.webp",
            "orphan.gif.webp",
            "index.html",
            "index.html.fr",
        ] {
            std::fs::write(base.join(name), name).unwrap();
        }
        (tmp, base)
    }

    fn variant_uri(base: &Path, uri_path: &str, suffixes: &[&str]) -> Option<String> {
        try_suffixed_variant_uri(base, uri_path, false, suffixes.iter().copied())
    }

    #[test]
    fn variant_uri_takes_first_suffix_on_disk() {
        let (_tmp, base) = variant_root();
        let result = variant_uri(&base, "/photo.jpg", &["avif", "webp"]);
        assert_eq!(result.as_deref(), Some("/photo.jpg.avif"));

        let result = variant_uri(&base, "/photo.jpg", &["webp", "avif"]);
        assert_eq!(result.as_deref(), Some("/photo.jpg.webp"));

        let result = variant_uri(&base, "/logo.png", &["avif", "webp"]);
        assert_eq!(result.as_deref(), Some("/logo.png.webp"));
    }

    #[test]
    fn variant_uri_with_any_suffix_kind() {
        let (_tmp, base) = variant_root();
        let result = variant_uri(&base, "/index.html", &["de", "fr", "en"]);
        assert_eq!(result.as_deref(), Some("/index.html.fr"));
    }

    #[test]
    fn variant_uri_none_without_variant_or_original() {
        let (_tmp, base) = variant_root();
        for uri_path in ["/missing.jpg", "/orphan.gif", "/photo.jpg.webp", "/"] {
            let result = variant_uri(&base, uri_path, &["avif", "webp"]);
            assert_eq!(result, None, "{uri_path}");
        }
        assert_eq!(variant_uri(&base, "/photo.jpg", &[]), None);
    }

    #[test]
    fn variant_uri_skips_variant_directory() {
        let (_tmp, base) = variant_root();
        std::fs::write(base.join("dir.png"), "png").unwrap();
        std::fs::create_dir(base.join("dir.png.avif")).unwrap();
        assert_eq!(variant_uri(&base, "/dir.png", &["avif"]), None);
    }

    #[test]
    fn variant_uri_rejects_unsafe_suffixes() {
        let (_tmp, base) = variant_root();
        std::fs::create_dir(base.join("photo.jpg.d")).unwrap();
        std::fs::write(base.join("photo.jpg.d/x"), "x").unwrap();
        for suffix in ["", "d/x", "d\\x", "..", "d%2fx", "a b", "fr;q"] {
            assert_eq!(
                variant_uri(&base, "/photo.jpg", &[suffix]),
                None,
                "{suffix}"
            );
        }
        assert_eq!(
            variant_uri(&base, "/photo.jpg", &["../x", "webp"]).as_deref(),
            Some("/photo.jpg.webp")
        );
    }

    #[test]
    fn variant_uri_rejects_hidden_path() {
        let (_tmp, base) = variant_root();
        std::fs::create_dir(base.join(".private")).unwrap();
        std::fs::write(base.join(".private/photo.jpg"), "jpg").unwrap();
        std::fs::write(base.join(".private/photo.jpg.webp"), "webp").unwrap();
        let uri_path = "/.private/photo.jpg";

        assert_eq!(variant_uri(&base, uri_path, &["webp"]), None);
        assert_eq!(
            try_suffixed_variant_uri(&base, uri_path, true, ["webp"]).as_deref(),
            Some("/.private/photo.jpg.webp")
        );
    }

    #[test]
    fn variant_uri_resolves_to_variant() {
        let (_tmp, base) = variant_root();
        std::fs::create_dir(base.join("a b")).unwrap();
        std::fs::write(base.join("a b/50%.png"), "png").unwrap();
        std::fs::write(base.join("a b/50%.png.webp"), "webp").unwrap();

        for uri_path in [
            "/a%20b/50%25.png",
            "/../a%20b/50%25.png",
            "/%2e%2e/a%20b/./50%25.png",
            "//a%20b//50%25.png",
        ] {
            let result = variant_uri(&base, uri_path, &["webp"]).expect(uri_path);
            assert_eq!(result, "/a b/50%25.png.webp", "{uri_path}");
            let resolved = sanitize_path(&base, &result).unwrap();
            assert_eq!(resolved, base.join("a b/50%.png.webp"), "{uri_path}");
        }
    }

    #[test]
    fn variant_uri_names_variant_not_request_tail() {
        let (_tmp, base) = variant_root();
        for uri_path in ["/./index.html", "//index.html", "/../index.html"] {
            let result = variant_uri(&base, uri_path, &["fr"]);
            assert_eq!(result.as_deref(), Some("/index.html.fr"), "{uri_path}");
        }
    }

    #[test]
    fn variant_uri_none_for_path_naming_a_directory() {
        let (_tmp, base) = variant_root();
        for uri_path in ["/index.html/", "/index.html%2F", "/index.html/."] {
            assert_eq!(variant_uri(&base, uri_path, &["fr"]), None, "{uri_path}");
        }
    }

    #[test]
    fn candidate_uri_takes_first_file_on_disk() {
        let (_tmp, base) = variant_root();
        std::fs::create_dir(base.join("dir.md")).unwrap();
        let candidates = ["missing.md", "dir.md", "index.html.fr", "photo.jpg.webp"];
        let result = try_variant_uri(&base, false, candidates.map(|name| base.join(name)));
        assert_eq!(result.as_deref(), Some("/index.html.fr"));

        assert_eq!(try_variant_uri(&base, false, []), None);
    }

    #[test]
    fn candidate_uri_none_outside_base() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let base = root.join("public");
        std::fs::create_dir_all(base.join("a")).unwrap();
        for name in ["public.md", "outside.md", "public/inside.md"] {
            std::fs::write(root.join(name), name).unwrap();
        }

        for candidate in [root.join("public.md"), root.join("outside.md")] {
            assert!(candidate.is_file(), "{candidate:?}");
            let result = try_variant_uri(&base, true, [candidate.clone()]);
            assert_eq!(result, None, "{candidate:?}");
        }
        for candidate in [base.clone(), PathBuf::from("inside.md"), PathBuf::new()] {
            let result = try_variant_uri(&base, true, [candidate.clone()]);
            assert_eq!(result, None, "{candidate:?}");
        }
        let result = try_variant_uri(&base, true, [base.join("inside.md")]);
        assert_eq!(result.as_deref(), Some("/inside.md"));
    }

    // On Windows, joining onto a canonical (verbatim) path resolves `..`
    #[cfg(unix)]
    #[test]
    fn candidate_uri_none_for_parent_dir_component() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let base = root.join("public");
        std::fs::create_dir_all(base.join("a")).unwrap();
        for name in ["outside.md", "public/inside.md"] {
            std::fs::write(root.join(name), name).unwrap();
        }

        for candidate in [
            base.join("../outside.md"),
            base.join("a/../../outside.md"),
            base.join("a/../inside.md"),
        ] {
            assert!(candidate.is_file(), "{candidate:?}");
            let result = try_variant_uri(&base, true, [candidate.clone()]);
            assert_eq!(result, None, "{candidate:?}");
        }
    }

    #[test]
    fn strip_base_takes_plain_names_only() {
        let base = Path::new("/srv/public");
        assert_eq!(
            strip_base(Path::new("/srv/public/a/b.md"), base),
            Some(Path::new("a/b.md"))
        );
        for path in [
            "/srv/public",
            "/srv/public.md",
            "/srv/b.md",
            "/srv/public/../b.md",
            "/srv/public/a/../b.md",
            "/srv/public/a/../../b.md",
            "a/b.md",
            "",
        ] {
            assert_eq!(strip_base(Path::new(path), base), None, "{path}");
        }
    }

    #[test]
    fn candidate_uri_applies_hidden_file_policy() {
        let (_tmp, base) = variant_root();
        std::fs::create_dir(base.join(".private")).unwrap();
        std::fs::write(base.join(".private/page.md"), "md").unwrap();
        std::fs::write(base.join(".page.md"), "md").unwrap();

        for (name, uri_path) in [
            (".private/page.md", "/.private/page.md"),
            (".page.md", "/.page.md"),
        ] {
            assert_eq!(try_variant_uri(&base, false, [base.join(name)]), None);
            let result = try_variant_uri(&base, true, [base.join(name)]);
            assert_eq!(result.as_deref(), Some(uri_path));
        }

        // A hidden candidate doesn't stop the lookup of the next one
        let candidates = [".page.md", "index.html.fr"].map(|name| base.join(name));
        let result = try_variant_uri(&base, false, candidates);
        assert_eq!(result.as_deref(), Some("/index.html.fr"));
    }

    #[test]
    fn uri_path_from_joins_components_with_slash() {
        let relative: PathBuf = ["a b", "50%.png.webp"].iter().collect();
        assert_eq!(
            uri_path_from(&relative).as_deref(),
            Some("/a b/50%25.png.webp")
        );
        assert_eq!(uri_path_from(Path::new("")), None);
        assert_eq!(uri_path_from(Path::new("a/../b")), None);
    }

    #[cfg(windows)]
    #[test]
    fn uri_path_from_replaces_backslash_separator() {
        let relative = Path::new(r"a b\50%.png.webp");
        assert_eq!(
            uri_path_from(relative).as_deref(),
            Some("/a b/50%25.png.webp")
        );
    }

    #[cfg(unix)]
    #[test]
    fn uri_path_from_keeps_backslash_in_unix_name() {
        let (_tmp, base) = variant_root();
        std::fs::write(base.join(r"a\b.png"), "png").unwrap();
        let uri_path = uri_path_from(Path::new(r"a\b.png")).unwrap();
        assert_eq!(uri_path, r"/a\b.png");
        assert_eq!(
            sanitize_path(&base, &uri_path).unwrap(),
            base.join(r"a\b.png")
        );
    }

    #[test]
    fn variant_uri_traversal_stays_in_base() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let base = root.join("public");
        std::fs::create_dir(&base).unwrap();
        std::fs::write(root.join("outside.jpg"), "jpg").unwrap();
        std::fs::write(root.join("outside.jpg.webp"), "webp").unwrap();

        for uri_path in [
            "/../outside.jpg",
            "/%2e%2e/outside.jpg",
            "/..%2foutside.jpg",
        ] {
            assert_eq!(variant_uri(&base, uri_path, &["webp"]), None, "{uri_path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn variant_uri_symlinked_variant_defers_to_static_handler() {
        // The symlink policy is enforced by the static-files handler on the
        // variant URI, like it is for any other file
        let (_tmp, base) = variant_root();
        std::fs::write(base.join("target.webp"), "webp").unwrap();
        std::fs::write(base.join("link.png"), "png").unwrap();
        std::os::unix::fs::symlink(base.join("target.webp"), base.join("link.png.webp")).unwrap();
        let result = variant_uri(&base, "/link.png", &["webp"]);
        assert_eq!(result.as_deref(), Some("/link.png.webp"));
    }
}

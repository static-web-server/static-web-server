// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

//! Spelling of redirect, rewrite and custom headers `source` globs.
//!
//! Sources are matched against [`crate::fs::path::rule_path`] spellings of request paths,
//! so their text is spelled the same way before it is compiled.

use percent_encoding::{AsciiSet, percent_encode, utf8_percent_encode};

use crate::fs::path::RULE_PATH_ENCODE;

/// Bytes [`rule_spelling`] percent-encodes in the text of a `source` glob between its
/// escapes and classes: the ones a rule path only holds encoded, except `/` and the glob
/// syntax `?`, `{` and `}`.
const SOURCE_ENCODE: &AsciiSet = &RULE_PATH_ENCODE
    .remove(b'/')
    .remove(b'?')
    .remove(b'{')
    .remove(b'}');

/// Returns the rule path spelling of the `source` glob of a redirect or rewrite, and
/// warns when it can match no request.
pub(crate) fn spelling(glob: &str) -> String {
    let spelling = rule_spelling(glob);
    if !can_match(&spelling) {
        tracing::warn!(
            "source {glob:?} matches no request: request paths are matched with a leading \
             `/`, without empty, `.` or `..` segments, and with `/` unencoded"
        );
    }
    spelling
}

/// Returns the rule path spelling of the `source` glob of a custom headers rule.
///
/// It gets no warning when it matches no rule path: a header source is still matched
/// against the request path as sent.
pub(crate) fn header_spelling(glob: &str) -> String {
    rule_spelling(glob)
}

/// Spells the text of a `source` glob the way rule paths are spelled: percent-escapes in
/// uppercase hex, and spaces, non-ASCII and other characters that need an escape encoded.
/// An escape of a character that rule paths hold as it is, such as `%61` or `%2B`, is
/// decoded (RFC 3986 §6.2.2.2), `*` and `,` as the literals `[*]` and `[,]`, since they
/// are glob syntax. A `%` that starts no escape becomes `%25`.
///
/// A character that rule paths hold percent-encoded is spelled that way too when the
/// glob quotes it, with a backslash (`\[`) or as the only member of a class (`[[]`).
/// A class that holds such a character in any other way is kept as written, with a
/// warning: it can't match that character. So is an unclosed class, which `globset`
/// rejects.
fn rule_spelling(glob: &str) -> String {
    let mut spelling = String::with_capacity(glob.len());
    let mut rest = glob;
    while let Some(i) = rest.find(['%', '\\', '[']) {
        spelling.extend(utf8_percent_encode(&rest[..i], SOURCE_ENCODE));
        rest = &rest[i..];
        let len = if rest.starts_with('%') {
            push_percent_escape(&mut spelling, rest)
        } else if rest.starts_with('[') {
            push_class(&mut spelling, rest, glob)
        } else {
            push_backslash_escape(&mut spelling, rest)
        };
        rest = &rest[len..];
    }
    spelling.extend(utf8_percent_encode(rest, SOURCE_ENCODE));
    spelling
}

/// Appends the spelling of the `%` that `rest` starts with, a percent-escape or a stray
/// `%`, and returns the length of the text it stands for.
fn push_percent_escape(spelling: &mut String, rest: &str) -> usize {
    let escape = rest
        .get(..3)
        .filter(|escape| escape.bytes().skip(1).all(|b| b.is_ascii_hexdigit()));
    let byte = escape.and_then(|escape| u8::from_str_radix(&escape[1..], 16).ok());
    match (escape, byte) {
        (_, Some(b @ (b'*' | b','))) => spelling.extend(['[', char::from(b), ']']),
        (_, Some(b)) if is_kept_in_rule_paths(b) => {
            spelling.push(char::from(b));
        }
        (Some(escape), _) => spelling.push_str(&escape.to_ascii_uppercase()),
        (None, _) => spelling.push_str("%25"),
    }
    escape.map_or(1, str::len)
}

/// Appends the spelling of the `\` that `rest` starts with and of the character it
/// escapes, and returns the length of the text they stand for.
///
/// Where `\` separates path segments it escapes nothing: `globset` reads it as `/`.
fn push_backslash_escape(spelling: &mut String, rest: &str) -> usize {
    let escaped = rest
        .chars()
        .nth(1)
        .filter(|_| !std::path::is_separator('\\'));
    match escaped {
        Some(c) if is_encoded_in_rule_paths(c) => push_encoded(spelling, c),
        Some(c) => spelling.extend(['\\', c]),
        None => spelling.push('\\'),
    }
    1 + escaped.map_or(0, char::len_utf8)
}

/// Appends the spelling of the class that `rest` starts with and returns the length of
/// the text it stands for. `glob` is the whole source, for the warnings.
///
/// A class matches one character of a rule path, where a percent-encoded character
/// takes three or more. Such a character is spelled encoded when it is the only member
/// (`[ ]` as `%20`). Among other members, in a range or negated, the class is kept as
/// written and a warning says that it matches the characters of the encoding (`%`, `2`
/// and `0`), never a space. So is a class with a `%`: a class reads no escape, `[%20]`
/// holds no space.
fn push_class(spelling: &mut String, rest: &str, glob: &str) -> usize {
    let Some(class) = Class::parse(rest) else {
        spelling.push_str(rest);
        return rest.len();
    };
    let encoded = class.ranges.iter().find_map(|&(start, end)| {
        let mut members = [start, end].into_iter().chain(start..=end);
        members.find(|&c| is_encoded_in_rule_paths(c))
    });
    match encoded {
        None => spelling.push_str(class.text),
        Some(c) if !class.negated && class.ranges == [(c, c)] => push_encoded(spelling, c),
        Some('%') => {
            tracing::warn!(
                "source {glob:?}: class {} holds '%', and an escape is not read inside a \
                 class: write the escape (%25 for '%' itself) outside the class",
                class.text
            );
            spelling.push_str(class.text);
        }
        Some(c) => {
            let mut encoding = String::new();
            push_encoded(&mut encoding, c);
            tracing::warn!(
                "source {glob:?}: class {} matches a single character, but a request path \
                 spells {c:?} as {encoding}; use an alternation instead, such as \
                 {{a,{encoding}}}, which counts as a capture group",
                class.text
            );
            spelling.push_str(class.text);
        }
    }
    class.text.len()
}

/// A glob class such as `[!a-c]`, read the way `globset` reads it.
struct Class<'a> {
    /// The text of the class, brackets included.
    text: &'a str,
    /// Whether the class matches the characters it doesn't hold.
    negated: bool,
    /// The members: ranges of characters, a single one as a range of itself.
    ranges: Vec<(char, char)>,
}

impl<'a> Class<'a> {
    /// Parses the class that `rest` starts with, `None` when nothing closes it.
    ///
    /// A leading `!` or `^` negates the class, a `]` right after is a member, and so is
    /// a `-` that is first or last. Nothing escapes a character.
    fn parse(rest: &'a str) -> Option<Self> {
        let mut chars = rest.char_indices().skip(1).peekable();
        let negated = chars.next_if(|&(_, c)| c == '!' || c == '^').is_some();
        let mut ranges: Vec<(char, char)> = Vec::new();
        let mut in_range = false;
        for (i, c) in chars {
            let range = ranges.last_mut();
            match (c, range) {
                (']', Some(_)) => {
                    ranges.extend(in_range.then_some(('-', '-')));
                    let text = &rest[..=i];
                    return Some(Self {
                        text,
                        negated,
                        ranges,
                    });
                }
                ('-', Some(_)) if !in_range => in_range = true,
                (_, Some(range)) if in_range => {
                    range.1 = c;
                    in_range = false;
                }
                _ => ranges.push((c, c)),
            }
        }
        None
    }
}

/// Appends the character `c` the way rule paths hold it, percent-encoded.
fn push_encoded(spelling: &mut String, c: char) {
    spelling.extend(utf8_percent_encode(
        c.encode_utf8(&mut [0; 4]),
        RULE_PATH_ENCODE,
    ));
}

/// Returns whether rule paths hold the character `c` percent-encoded. `/` is not: it
/// separates their segments.
fn is_encoded_in_rule_paths(c: char) -> bool {
    c != '/' && !u8::try_from(c).is_ok_and(is_kept_in_rule_paths)
}

/// Returns whether rule paths hold the byte `b` as it is, not percent-encoded.
fn is_kept_in_rule_paths(b: u8) -> bool {
    percent_encode(&[b], RULE_PATH_ENCODE)
        .next()
        .is_some_and(|chunk| chunk.len() == 1)
}

/// Returns whether a source glob in rule path spelling can match a rule path: it starts
/// with `/` or with a wildcard, group or class, and holds no empty, `.` or `..` segment,
/// nor an escape of `/`. On Windows, nor of `\`, which separates segments there.
fn can_match(spelling: &str) -> bool {
    spelling.starts_with(['/', '*', '?', '{', '['])
        && !spelling.contains("//")
        && !spelling
            .split('/')
            .any(|segment| segment == "." || segment == "..")
        && !spelling.contains("%2F")
        && !(cfg!(windows) && spelling.contains("%5C"))
}

#[cfg(test)]
mod tests {
    use super::{can_match, rule_spelling};

    #[test]
    fn source_takes_rule_path_spelling() {
        for (glob, spelling) in [
            ("/assets/{*}.{js,css}", "/assets/{*}.{js,css}"),
            ("/caf%c3%a9/x", "/caf%C3%A9/x"),
            ("/café/**", "/caf%C3%A9/**"),
            ("/my file|<1>", "/my%20file%7C%3C1%3E"),
            ("/a[!b]?\\*^]", "/a[!b]?\\*%5E%5D"),
            ("/100%/%zz/%a", "/100%25/%25zz/%25a"),
            ("/ünï/%e2%82%ac", "/%C3%BCn%C3%AF/%E2%82%AC"),
            ("/%é", "/%25%C3%A9"),
        ] {
            assert_eq!(rule_spelling(glob), spelling, "{glob}");
        }
    }

    #[test]
    fn source_unreserved_escapes_are_decoded() {
        for (glob, spelling) in [
            ("/%61dmin/**", "/admin/**"),
            ("/%2d%2E%5f%7e%41%7A%30%39", "/-._~Az09"),
            ("/a%2Bb%3a%40%21%24%26%27%28%29%3B%3D", "/a+b:@!$&'();="),
            ("/%2f%5c%25%20%5B%7b%3F", "/%2F%5C%25%20%5B%7B%3F"),
            ("/a%2Ab%2cc", "/a[*]b[,]c"),
        ] {
            assert_eq!(rule_spelling(glob), spelling, "{glob}");
        }
    }

    #[test]
    fn source_quoted_characters_take_rule_path_spelling() {
        for (glob, spelling) in [
            ("/a[[]b", "/a%5Bb"),
            ("/a[{]b[}]", "/a%7Bb%7D"),
            ("/a[ ]b", "/a%20b"),
            ("/caf[é]", "/caf%C3%A9"),
            ("/a[?]b[%]", "/a%3Fb%25"),
            ("/a[]]b", "/a%5Db"),
            ("/a[\\]]b", "/a%5C%5Db"),
            ("/a[.]b[*][,][-][/]", "/a[.]b[*][,][-][/]"),
            ("/[a-c][!a-c][^xyz][!-]", "/[a-c][!a-c][^xyz][!-]"),
            ("/[+-9][a-]", "/[+-9][a-]"),
            ("/{[[],x}", "/{%5B,x}"),
        ] {
            assert_eq!(rule_spelling(glob), spelling, "{glob}");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn source_backslash_escapes_take_rule_path_spelling() {
        for (glob, spelling) in [
            ("/a\\[b\\]", "/a%5Bb%5D"),
            ("/a\\{b\\}", "/a%7Bb%7D"),
            ("/a\\?b\\^\\\\", "/a%3Fb%5E%5C"),
            ("/a\\ b\\é", "/a%20b%C3%A9"),
            ("/100\\%41", "/100%2541"),
            ("/a\\*b\\,c\\/d", "/a\\*b\\,c\\/d"),
            ("/a\\", "/a\\"),
        ] {
            assert_eq!(rule_spelling(glob), spelling, "{glob}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn source_backslash_separates_segments() {
        assert_eq!(rule_spelling("/a\\b\\"), "/a\\b\\");
    }

    /// Such a class fails startup in v3. Here it is kept as written, so a configuration
    /// that started before still does, and the text around it is spelled.
    #[test]
    fn source_class_that_cannot_be_spelled_is_kept() {
        for (glob, spelling) in [
            ("/[a b]x", "/[a b]x"),
            ("/caf%c3%a9/[éa]", "/caf%C3%A9/[éa]"),
            ("/a[! ]b", "/a[! ]b"),
            ("/a[A-z]b/%61", "/a[A-z]b/a"),
            ("/a[%20]b", "/a[%20]b"),
            ("/a[x%2Ay]b c", "/a[x%2Ay]b%20c"),
        ] {
            assert_eq!(rule_spelling(glob), spelling, "{glob}");
        }
        assert_eq!(rule_spelling("/a[%]b"), "/a%25b");
    }

    #[test]
    fn source_unclosed_class_is_kept_for_globset_to_reject() {
        for glob in ["/a[bc", "/a[", "/a[]", "/a[!]", "/a[b%2Ac", "/{a,[b}"] {
            assert!(
                rule_spelling(glob).ends_with(&glob[glob.find('[').unwrap()..]),
                "{glob}"
            );
            assert!(globset::Glob::new(&rule_spelling(glob)).is_err(), "{glob}");
        }
    }

    #[test]
    fn source_that_can_never_match_is_detected() {
        for source in [
            "admin/**",
            "%2Fadmin",
            "/a//b",
            "//a",
            "/a/./b",
            "/a/..",
            "/a/%2e%2E/b",
            "/a%2fb",
            "/a/%2F",
        ] {
            assert!(!can_match(&rule_spelling(source)), "{source}");
        }
        for source in [
            "/",
            "/admin/**",
            "/a/b/",
            "**/{*}.js",
            "*.js",
            "{/a,/b}",
            "[/]x",
            "/a.b/..c/.d",
            "/%61dmin",
            "/a%20b",
        ] {
            assert!(can_match(&rule_spelling(source)), "{source}");
        }
        assert_eq!(can_match(&rule_spelling("/a%5Cb")), cfg!(not(windows)));
    }
}

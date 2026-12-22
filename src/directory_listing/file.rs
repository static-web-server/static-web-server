// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

use jiff::{Timestamp, tz::TimeZone};
use serde::{Serialize, Serializer};
use std::ffi::{OsStr, OsString};
use std::fmt::Display;

const DATETIME_FORMAT_UTC: &str = "%FT%TZ";
const DATETIME_FORMAT_LOCAL: &str = "%F %T";

#[derive(Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum FileType {
    Directory,
    File,
}

/// Defines a file entry and its properties.
#[derive(Serialize)]
pub(crate) struct FileEntry {
    #[serde(serialize_with = "serialize_name")]
    pub(crate) name: OsString,
    #[serde(serialize_with = "serialize_mtime")]
    pub(crate) mtime: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) size: Option<u64>,
    pub(crate) r#type: FileType,
    #[serde(skip_serializing)]
    pub(crate) uri: String,
}

impl FileEntry {
    pub(crate) fn is_dir(&self) -> bool {
        self.r#type == FileType::Directory
    }
}

/// Format a modification time as `YYYY-MM-DD HH:MM:SS` in the given time zone.
pub(crate) fn format_mtime(mtime: Timestamp, tz: &TimeZone) -> impl Display {
    tz.to_datetime(mtime).strftime(DATETIME_FORMAT_LOCAL)
}

/// Serialize FileEntry::name
fn serialize_name<S: Serializer>(name: &OsStr, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&name.to_string_lossy())
}

/// Serialize FileEntry::mtime field
fn serialize_mtime<S: Serializer>(
    mtime: &Option<Timestamp>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match mtime {
        Some(mtime) => serializer.collect_str(&mtime.strftime(DATETIME_FORMAT_UTC)),
        None => serializer.serialize_str(""),
    }
}

#[cfg(test)]
mod tests {
    use super::format_mtime;
    use jiff::{Timestamp, tz::TimeZone};

    #[test]
    fn format_mtime_applies_zone_offset_and_dst() {
        // A POSIX rule needs no time zone database, so this runs on every target.
        let new_york = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        let cases = [
            ("2026-01-02T03:04:05Z", "2026-01-01 22:04:05"),
            ("2026-07-02T03:04:05Z", "2026-07-01 23:04:05"),
            ("2026-03-08T06:59:59Z", "2026-03-08 01:59:59"),
            ("2026-03-08T07:00:00Z", "2026-03-08 03:00:00"),
        ];
        for (utc, local) in cases {
            let mtime: Timestamp = utc.parse().unwrap();
            assert_eq!(format_mtime(mtime, &new_york).to_string(), local);
        }
    }

    #[test]
    fn format_mtime_drops_fraction_before_epoch() {
        let mtime: Timestamp = "1969-12-31T23:59:58.5Z".parse().unwrap();
        assert_eq!(
            format_mtime(mtime, &TimeZone::UTC).to_string(),
            "1969-12-31 23:59:58"
        );
    }
}

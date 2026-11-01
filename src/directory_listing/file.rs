// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

use serde::{Serialize, Serializer, ser::Error};
use std::ffi::{OsStr, OsString};
use std::time::SystemTime;
use time::{
    OffsetDateTime, UtcOffset, format_description::BorrowedFormatItem, macros::format_description,
};

pub(crate) const DATETIME_FORMAT_UTC: &[BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]Z");
pub(crate) const DATETIME_FORMAT_LOCAL: &[BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day] [hour]:[minute]:[second]");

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
    pub(crate) mtime: Option<OffsetDateTime>,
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

/// Serialize FileEntry::name
fn serialize_name<S: Serializer>(name: &OsStr, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&name.to_string_lossy())
}

/// Converts a file modification time to local time, or UTC if the local offset is unknown.
/// Returns `None` for a time out of the supported range (years -9999 to 9999).
pub(crate) fn local_mtime(mtime: SystemTime) -> Option<OffsetDateTime> {
    let utc = match mtime.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => OffsetDateTime::UNIX_EPOCH.checked_add(after.try_into().ok()?),
        Err(before) => OffsetDateTime::UNIX_EPOCH.checked_sub(before.duration().try_into().ok()?),
    }?;
    Some(UtcOffset::local_offset_at(utc).map_or(utc, |offset| utc.to_offset(offset)))
}

/// Serialize FileEntry::mtime field
fn serialize_mtime<S: Serializer>(
    mtime: &Option<OffsetDateTime>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match mtime {
        Some(dt) => serializer.serialize_str(
            &dt.to_offset(UtcOffset::UTC)
                .format(DATETIME_FORMAT_UTC)
                .map_err(S::Error::custom)?,
        ),
        None => serializer.serialize_str(""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use time::macros::datetime;

    #[test]
    fn local_mtime_keeps_the_instant() {
        let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_780_098_227);
        let dt = local_mtime(mtime).unwrap();
        assert_eq!(dt, datetime!(2026-05-29 23:43:47 UTC));
    }

    #[test]
    fn local_mtime_before_the_epoch() {
        let mtime = SystemTime::UNIX_EPOCH - Duration::from_secs(86_400);
        assert_eq!(local_mtime(mtime).unwrap(), datetime!(1969-12-31 00:00 UTC));
    }

    #[test]
    fn local_mtime_out_of_range_is_none() {
        let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(400_000_000_000);
        assert_eq!(local_mtime(mtime), None);
    }

    #[test]
    fn mtime_formats() {
        let dt = datetime!(2026-05-29 23:43:47.5 +02:00);
        assert_eq!(
            dt.format(DATETIME_FORMAT_LOCAL).unwrap(),
            "2026-05-29 23:43:47"
        );

        let entry = FileEntry {
            name: "a.txt".into(),
            mtime: Some(dt),
            size: None,
            r#type: FileType::File,
            uri: String::new(),
        };
        let json = serde_json::to_value(&entry).unwrap();
        assert_eq!(json["mtime"], "2026-05-29T21:43:47Z");
    }
}

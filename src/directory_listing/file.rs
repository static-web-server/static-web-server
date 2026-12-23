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

const DATETIME_FORMAT_UTC: &[BorrowedFormatItem<'_>] =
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

/// Converts a modification time to local time, or UTC if the local offset is unknown.
/// Returns `None` if the time is out of range.
pub(crate) fn local_mtime(mtime: SystemTime) -> Option<OffsetDateTime> {
    let utc = match mtime.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => OffsetDateTime::UNIX_EPOCH.checked_add(after.try_into().ok()?),
        Err(before) => OffsetDateTime::UNIX_EPOCH.checked_sub(before.duration().try_into().ok()?),
    }?;
    match UtcOffset::local_offset_at(utc) {
        Ok(offset) => utc.checked_to_offset(offset),
        Err(_) => Some(utc),
    }
}

/// Serialize FileEntry::name
fn serialize_name<S: Serializer>(name: &OsStr, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&name.to_string_lossy())
}

/// Serialize FileEntry::mtime field
fn serialize_mtime<S: Serializer>(
    mtime: &Option<OffsetDateTime>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match mtime {
        Some(mtime) => serializer.serialize_str(
            &mtime
                .to_offset(UtcOffset::UTC)
                .format(DATETIME_FORMAT_UTC)
                .map_err(S::Error::custom)?,
        ),
        None => serializer.serialize_str(""),
    }
}

#[cfg(test)]
mod tests {
    use super::local_mtime;
    use std::time::{Duration, SystemTime};
    use time::macros::datetime;

    #[test]
    fn local_mtime_keeps_the_instant() {
        let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_323_045);
        assert_eq!(local_mtime(mtime), Some(datetime!(2026-01-02 03:04:05 UTC)));
    }

    #[test]
    fn local_mtime_before_epoch() {
        let mtime = SystemTime::UNIX_EPOCH - Duration::from_millis(1_500);
        assert_eq!(
            local_mtime(mtime),
            Some(datetime!(1969-12-31 23:59:58.5 UTC))
        );
    }

    #[test]
    fn local_mtime_out_of_range_is_none() {
        // Around the year 14645, past the last year `time` supports.
        let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs(400_000_000_000);
        assert_eq!(local_mtime(mtime), None);
    }
}

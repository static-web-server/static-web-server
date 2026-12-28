// SPDX-License-Identifier: MIT OR Apache-2.0
// This file is part of Static Web Server.
// See https://static-web-server.net/ for more information
// Copyright (C) 2019-present Jose Quintana <joseluisq.net>

use std::path::{Path, PathBuf};

use crate::fs::path::entry_rule_path;
use crate::static_files::RequestRules;
use crate::url_rules::RuleSources;

/// The redirect and rewrite rules that the entries of a directory are checked against.
pub(crate) struct EntryRules {
    /// Sources of the rules that apply to the request host.
    sources: RuleSources,
    /// Root directory, as the paths of the entries start with it.
    root: PathBuf,
}

impl EntryRules {
    /// Collects the rules that apply to the host of the request of `rules`, for entries
    /// below `root`.
    pub(crate) fn new(rules: &RequestRules<'_>, root: &Path) -> Self {
        Self {
            sources: RuleSources::new(rules),
            root: root.to_path_buf(),
        }
    }

    /// Returns whether a request for the URL of the entry at `path` would meet a rule
    /// instead of being served the entry. So does an entry that is not below the root.
    pub(crate) fn is_match(&self, path: &Path, is_dir: bool) -> bool {
        let Ok(path) = path.strip_prefix(&self.root) else {
            return true;
        };
        self.sources.is_match(&entry_rule_path(path, is_dir))
    }
}

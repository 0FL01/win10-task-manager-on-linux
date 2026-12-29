/* Copyright 2026 Mission Center Developers
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

//! The machine a snapshot describes. PIDs and control group paths are unique only within one
//! kernel, so rows are keyed by host as well. Only the local machine is supported so far.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    /// Stable key, independent of the name; never contains `/` or `;` (row keys, settings)
    pub id: String,
    /// Host name for display; empty when unknown
    pub name: String,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            id: Self::LOCAL_ID.into(),
            name: String::new(),
        }
    }
}

impl Host {
    pub const LOCAL_ID: &str = "local";

    /// This machine, with its current name.
    pub fn local() -> Self {
        let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
        Self {
            name: name.trim().to_owned(),
            ..Self::default()
        }
    }
}

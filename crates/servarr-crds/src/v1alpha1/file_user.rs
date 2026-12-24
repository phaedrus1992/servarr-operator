//! A sync user of the file server, and the rules of its name and folders.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Accounts that the image already has. A sync user with one of these names would
/// not get its own uid.
const SYSTEM_ACCOUNTS: &[&str] = &[
    "root", "bin", "daemon", "lp", "sync", "shutdown", "halt", "mail", "news", "uucp", "cron",
    "ftp", "sshd", "games", "ntp", "guest", "nobody",
];

/// Lower uids belong to the accounts of the image.
pub const MIN_SYNC_UID: i64 = 1000;
/// The uid of `nobody`.
const NOBODY_UID: i64 = 65534;

/// A sync user of the file server.
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileUser {
    /// Username.
    pub name: String,
    /// User ID. The user reads the library with this ID.
    pub uid: i64,
    /// Group ID.
    pub gid: i64,
    /// SSH public keys (one per line).
    #[serde(default)]
    pub public_keys: String,
    /// Library folders that the user can read. Each entry is the name of a volume or
    /// NFS mount, with an optional path below it, such as `tv/Taskmaster`.
    #[serde(default)]
    pub folders: Vec<String>,
    /// Let the user read every library volume and NFS mount.
    #[serde(default)]
    pub all_folders: bool,
}

impl FileUser {
    /// Whether the name can be a sync account. The name goes into the `sshd` settings,
    /// so it must hold no space, newline, colon, or comma.
    pub fn has_valid_name(&self) -> bool {
        is_valid_ssh_username(&self.name) && !SYSTEM_ACCOUNTS.contains(&self.name.as_str())
    }

    /// Whether the server can make this account. The webhook can be off, so the builder
    /// asks again.
    pub fn is_buildable(&self) -> bool {
        self.has_valid_name() && self.has_valid_uid() && self.gid > 0
    }

    /// Whether the server makes an account for this user. Password login is off, so a
    /// user with no key line can never log in.
    pub fn can_log_in(&self) -> bool {
        let key = |line: &str| !line.trim().is_empty() && !line.trim().starts_with('#');
        self.is_buildable() && self.public_keys.lines().any(key)
    }

    /// Whether the uid is free for a sync account.
    pub fn has_valid_uid(&self) -> bool {
        self.uid >= MIN_SYNC_UID && self.uid != NOBODY_UID
    }
}

/// An absolute path that can go into `SSH_USERS`, where `,` separates the records and
/// `:` the fields of a record.
pub fn is_valid_shell_path(shell: &str) -> bool {
    shell.starts_with('/')
        && !shell
            .chars()
            .any(|c| matches!(c, ':' | ',' | '"' | '\\' | '$' | '`') || c.is_whitespace())
}

/// `^[a-z_][a-z0-9_-]{0,31}$`
pub fn is_valid_ssh_username(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, 'a'..='z' | '_') {
        return false;
    }
    // All valid chars are ASCII, so byte length == char count.
    name.len() <= 32 && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-'))
}

/// The segments of a folder, or `None` when it is not a plain relative path. A folder
/// becomes a `subPath` and part of a mount path, so it must stay inside both.
pub fn folder_segments(folder: &str) -> Option<Vec<&str>> {
    let segments: Vec<&str> = folder.split('/').collect();
    segments
        .iter()
        .all(|segment| {
            !matches!(*segment, "" | "." | "..")
                && !segment.chars().any(|c| c == ':' || c.is_control())
        })
        .then_some(segments)
}

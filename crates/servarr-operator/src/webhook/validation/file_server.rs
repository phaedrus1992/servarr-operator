//! Checks of the `FileServer` users and folders.
//! Design: docs/superpowers/specs/2026-12-24-ssh-file-server-design.md

use std::collections::BTreeSet;

use servarr_crds::{AppConfig, FileUser, ServarrAppSpec};

use super::ssh::is_valid_ssh_username;

/// Accounts that the image already has. A sync user with one of these names would
/// not get its own uid.
const SYSTEM_ACCOUNTS: &[&str] = &["root", "bin", "daemon", "nobody", "sshd"];

/// The volume of the server keys, which is not part of the library.
const HOST_KEYS_VOLUME: &str = "host-keys";

pub(super) fn validate_file_server(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    let Some(AppConfig::FileServer(ref config)) = spec.app_config else {
        return;
    };
    let library = library_names(spec);
    let mut names = BTreeSet::new();
    let mut uids = BTreeSet::new();
    for user in &config.users {
        validate_identity(user, errors);
        if !names.insert(user.name.as_str()) {
            errors.push(format!(
                "appConfig.fileServer.users: the name {:?} is listed two times; give each user \
                 its own name",
                user.name
            ));
        }
        if !uids.insert(user.uid) {
            errors.push(format!(
                "appConfig.fileServer.users[{:?}]: uid {} belongs to another user; give each \
                 user its own uid",
                user.name, user.uid
            ));
        }
        validate_folders(user, &library, errors);
    }
}

/// The names that a folder can start with.
fn library_names(spec: &ServarrAppSpec) -> BTreeSet<&str> {
    let Some(persistence) = spec.persistence.as_ref() else {
        return BTreeSet::new();
    };
    let volumes = persistence.volumes.iter().map(|v| v.name.as_str());
    let nfs = persistence.nfs_mounts.iter().map(|n| n.name.as_str());
    volumes
        .chain(nfs)
        .filter(|name| *name != HOST_KEYS_VOLUME)
        .collect()
}

fn validate_identity(user: &FileUser, errors: &mut Vec<String>) {
    let name = &user.name;
    if !is_valid_ssh_username(name) || SYSTEM_ACCOUNTS.contains(&name.as_str()) {
        errors.push(format!(
            "appConfig.fileServer.users[].name {name:?} must match ^[a-z_][a-z0-9_-]{{0,31}}$ \
             and must not be a system account"
        ));
    }
    for (field, id) in [("uid", user.uid), ("gid", user.gid)] {
        if id <= 0 {
            errors.push(format!(
                "appConfig.fileServer.users[{name:?}].{field} must be above 0, got {id}"
            ));
        }
    }
}

fn validate_folders(user: &FileUser, library: &BTreeSet<&str>, errors: &mut Vec<String>) {
    let name = &user.name;
    if user.all_folders && !user.folders.is_empty() {
        errors.push(format!(
            "appConfig.fileServer.users[{name:?}] sets folders and allFolders; keep one of them"
        ));
        return;
    }
    let mut accepted: Vec<Vec<&str>> = Vec::new();
    for folder in &user.folders {
        let segments: Vec<&str> = folder.split('/').collect();
        if !is_plain_folder(&segments) {
            errors.push(format!(
                "appConfig.fileServer.users[{name:?}].folders {folder:?} must be a relative path \
                 with no empty, \".\" or \"..\" segment, no \":\" and no control character"
            ));
        } else if !segments
            .first()
            .is_some_and(|first| library.contains(first))
        {
            errors.push(format!(
                "appConfig.fileServer.users[{name:?}].folders {folder:?} does not start with the \
                 name of a library volume or NFS mount in persistence"
            ));
        } else if accepted
            .iter()
            .any(|other| other.starts_with(&segments) || segments.starts_with(other))
        {
            errors.push(format!(
                "appConfig.fileServer.users[{name:?}].folders {folder:?} overlaps another folder \
                 of the user; keep only the outer one"
            ));
        } else {
            accepted.push(segments);
        }
    }
}

/// A folder becomes a `subPath` and part of a mount path, so it must stay inside both.
fn is_plain_folder(segments: &[&str]) -> bool {
    segments.iter().all(|segment| {
        !matches!(*segment, "" | "." | "..") && !segment.chars().any(|c| c == ':' || c.is_control())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use servarr_crds::{AppType, FileServerConfig, NfsMount, PersistenceSpec, PvcVolume};

    fn user(name: &str, uid: i64, folders: &[&str]) -> FileUser {
        FileUser {
            name: name.into(),
            uid,
            gid: uid,
            folders: folders.iter().map(ToString::to_string).collect(),
            ..Default::default()
        }
    }

    fn errors_for(users: Vec<FileUser>) -> Vec<String> {
        let nfs = |name: &str| NfsMount {
            name: name.into(),
            server: "nas".into(),
            path: format!("/volume1/{name}"),
            mount_path: format!("/{name}"),
            read_only: true,
        };
        let spec = ServarrAppSpec {
            app: AppType::FileServer,
            persistence: Some(PersistenceSpec {
                volumes: vec![PvcVolume {
                    name: "music".into(),
                    mount_path: "/music".into(),
                    ..Default::default()
                }],
                nfs_mounts: vec![nfs("movies"), nfs("tv")],
                ..Default::default()
            }),
            app_config: Some(AppConfig::FileServer(FileServerConfig {
                users,
                ..Default::default()
            })),
            ..Default::default()
        };
        let mut errors = Vec::new();
        validate_file_server(&spec, &mut errors);
        errors
    }

    #[test]
    fn a_listed_subfolder_of_a_library_mount_is_accepted() {
        let errors = errors_for(vec![
            user("alice", 1000, &["movies", "tv/Taskmaster", "music"]),
            user("bob", 1001, &[]),
        ]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn two_folders_with_a_shared_prefix_in_their_names_are_accepted() {
        let errors = errors_for(vec![user("alice", 1000, &["tv/Lost", "tv/Lost Girl"])]);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn a_folder_that_is_not_a_plain_library_path_is_refused() {
        for folder in [
            "/movies",
            "movies/",
            "movies//x",
            "movies/./x",
            "movies/../tv",
            "..",
            "",
            "movies/a:b",
            "movies/a\nb",
            "films",
            "host-keys",
        ] {
            let errors = errors_for(vec![user("alice", 1000, &[folder])]);
            assert_eq!(errors.len(), 1, "{folder:?}: {errors:?}");
            assert!(errors[0].contains("alice"), "{errors:?}");
        }
    }

    #[test]
    fn a_folder_inside_another_folder_of_the_same_user_is_refused() {
        for folders in [
            ["tv", "tv/Taskmaster"],
            ["tv/Taskmaster", "tv"],
            ["tv", "tv"],
        ] {
            let errors = errors_for(vec![user("alice", 1000, &folders)]);
            assert_eq!(errors.len(), 1, "{folders:?}: {errors:?}");
        }
    }

    #[test]
    fn folders_with_all_folders_is_refused() {
        let mut alice = user("alice", 1000, &["movies"]);
        alice.all_folders = true;
        assert_eq!(errors_for(vec![alice]).len(), 1);
    }

    #[test]
    fn a_name_that_cannot_be_a_sync_user_is_refused() {
        for name in [
            "Alice", "a b", "", "root", "nobody", "sshd", "daemon", "bin",
        ] {
            let errors = errors_for(vec![user(name, 1000, &[])]);
            assert_eq!(errors.len(), 1, "{name:?}: {errors:?}");
        }
    }

    #[test]
    fn a_root_id_is_refused() {
        assert_eq!(errors_for(vec![user("alice", 0, &[])]).len(), 2);
    }

    #[test]
    fn two_users_with_one_name_or_uid_are_refused() {
        let same_name = errors_for(vec![user("alice", 1000, &[]), user("alice", 1001, &[])]);
        assert_eq!(same_name.len(), 1, "{same_name:?}");
        let same_uid = errors_for(vec![user("alice", 1000, &[]), user("bob", 1000, &[])]);
        assert_eq!(same_uid.len(), 1, "{same_uid:?}");
    }
}

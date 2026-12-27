//! Tests for the image-override loading path in [`super`]: `load_image_overrides`,
//! `read_override_repo` / `read_override_tag`, and `effective_image`. Split out of
//! `context.rs` to keep that file under the module budget (#548).

use super::*;

// ── load_image_overrides ──

#[test]
fn load_image_overrides_picks_up_repo_and_tag() {
    temp_env::with_vars(
        [
            ("DEFAULT_IMAGE_SONARR_REPO", Some("ghcr.io/custom/sonarr")),
            ("DEFAULT_IMAGE_SONARR_TAG", Some("4.0")),
        ],
        || {
            let (overrides, _legacy) = load_image_overrides();
            let spec = overrides.get("sonarr").expect("sonarr override missing");
            assert_eq!(spec.repository, "ghcr.io/custom/sonarr");
            assert_eq!(spec.tag, "4.0");
            assert_eq!(spec.pull_policy, "IfNotPresent");
            assert!(spec.digest.is_empty());
        },
    );
}

#[test]
fn load_image_overrides_tag_defaults_to_empty() {
    temp_env::with_vars(
        [
            ("DEFAULT_IMAGE_RADARR_REPO", Some("my-repo/radarr")),
            ("DEFAULT_IMAGE_RADARR_TAG", None::<&str>),
        ],
        || {
            let (overrides, _legacy) = load_image_overrides();
            let spec = overrides.get("radarr").expect("radarr override missing");
            assert_eq!(spec.repository, "my-repo/radarr");
            assert!(spec.tag.is_empty());
        },
    );
}

/// Builds an `OsString` that is not valid UTF-8, to exercise the unreadable-value branch.
#[cfg(unix)]
fn invalid_utf8() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(vec![0x34, 0x80, 0x30])
}

/// #734: a present-but-unreadable tag must not pair the user's repository with the
/// operator's compiled default tag. That names an image the user never requested, and it may
/// not exist in the registry at all.
#[test]
#[cfg(unix)]
fn load_image_overrides_drops_the_whole_override_on_an_unreadable_tag() {
    temp_env::with_var("DEFAULT_IMAGE_SONARR_REPO", Some("myrepo/sonarr"), || {
        temp_env::with_var("DEFAULT_IMAGE_SONARR_TAG", Some(invalid_utf8()), || {
            let (overrides, _legacy) = load_image_overrides();
            assert!(
                !overrides.contains_key("sonarr"),
                "an unreadable tag must not yield a hybrid repo/tag pairing"
            );
        });
    });
}

/// The repository half gets the same treatment as the tag half. Keeping a readable tag
/// beside the operator's own repository would name an image nobody requested.
#[test]
#[cfg(unix)]
fn load_image_overrides_drops_the_whole_override_on_an_unreadable_repo() {
    temp_env::with_var("DEFAULT_IMAGE_SONARR_TAG", Some("4.0"), || {
        temp_env::with_var("DEFAULT_IMAGE_SONARR_REPO", Some(invalid_utf8()), || {
            let (overrides, _legacy) = load_image_overrides();
            assert!(
                !overrides.contains_key("sonarr"),
                "an unreadable repository must not keep the readable tag beside a default repo"
            );
        });
    });
}

/// #38: an *unset* tag is deliberate. The chart renders `value: ""` when a user overrides
/// only `repository`, and the compiled default tag fills it in during the merge.
#[test]
fn load_image_overrides_keeps_the_override_when_the_tag_is_merely_unset() {
    temp_env::with_vars(
        [
            ("DEFAULT_IMAGE_SONARR_REPO", Some("myrepo/sonarr")),
            ("DEFAULT_IMAGE_SONARR_TAG", None::<&str>),
        ],
        || {
            let (overrides, _legacy) = load_image_overrides();
            let spec = overrides
                .get("sonarr")
                .expect("an unset tag keeps the override");
            assert_eq!(spec.repository, "myrepo/sonarr");
            assert!(spec.tag.is_empty());
        },
    );
}

/// The same rule applies to the deprecated pre-rename fallback.
#[test]
#[cfg(unix)]
fn load_image_overrides_drops_the_legacy_override_on_an_unreadable_tag() {
    temp_env::with_vars(
        [
            ("DEFAULT_IMAGE_SEERR_REPO", None::<&str>),
            ("DEFAULT_IMAGE_SEERR_TAG", None::<&str>),
            ("DEFAULT_IMAGE_OVERSEERR_REPO", Some("myrepo/overseerr")),
        ],
        || {
            temp_env::with_var("DEFAULT_IMAGE_OVERSEERR_TAG", Some(invalid_utf8()), || {
                let (overrides, legacy) = load_image_overrides();
                assert!(!overrides.contains_key("seerr"));
                assert!(!legacy.contains("seerr"));
            });
        },
    );
}

/// #734: the log must name the image that will actually be pulled, so a reader can confirm
/// an override took effect. The raw override alone prints an empty tag.
#[test]
fn effective_image_fills_an_empty_tag_from_the_compiled_default() {
    let spec = ImageSpec {
        repository: "myrepo/sonarr".into(),
        tag: String::new(),
        digest: String::new(),
        pull_policy: "IfNotPresent".into(),
    };
    let rendered = effective_image(&AppType::Sonarr, &spec);
    assert!(rendered.starts_with("myrepo/sonarr:"), "{rendered}");
    assert!(
        !rendered.ends_with(':'),
        "the tag must come from the compiled default, got {rendered}"
    );
}

fn arb_image_spec() -> impl proptest::strategy::Strategy<Value = ImageSpec> {
    use proptest::prelude::*;
    ("[a-z0-9/._-]{0,24}", "[a-zA-Z0-9._-]{0,16}").prop_map(|(repository, tag)| ImageSpec {
        repository,
        tag,
        digest: String::new(),
        pull_policy: "IfNotPresent".into(),
    })
}

proptest::proptest! {
    /// Every app in `AppType::ALL` has a compiled default with both halves filled, so the
    /// merge can never leave a half empty. A rendered `repo:` or `:tag` is a broken image
    /// reference, and the log exists to let a reader confirm which image will be pulled.
    #[test]
    fn effective_image_never_renders_an_empty_half(
        index in 0usize..AppType::ALL.len(),
        spec in arb_image_spec(),
    ) {
        let app = &AppType::ALL[index];
        let rendered = effective_image(app, &spec);
        proptest::prop_assert!(!rendered.starts_with(':'), "{0}", rendered);
        proptest::prop_assert!(!rendered.ends_with(':'), "{0}", rendered);
    }

    /// A half the user set explicitly always survives the merge. The compiled default fills
    /// the empty halves only — it never overwrites a value the user chose.
    #[test]
    fn effective_image_keeps_every_half_the_user_set(
        index in 0usize..AppType::ALL.len(),
        spec in arb_image_spec(),
    ) {
        let app = &AppType::ALL[index];
        let rendered = effective_image(app, &spec);
        let repo_prefix = format!("{}:", spec.repository);
        let tag_suffix = format!(":{}", spec.tag);
        if !spec.repository.is_empty() {
            proptest::prop_assert!(rendered.starts_with(&repo_prefix), "{0}", rendered);
        }
        if !spec.tag.is_empty() {
            proptest::prop_assert!(rendered.ends_with(&tag_suffix), "{0}", rendered);
        }
    }
}

#[test]
fn effective_image_keeps_an_explicit_tag() {
    let spec = ImageSpec {
        repository: "myrepo/sonarr".into(),
        tag: "4.0".into(),
        digest: String::new(),
        pull_policy: "IfNotPresent".into(),
    };
    assert_eq!(
        effective_image(&AppType::Sonarr, &spec),
        "myrepo/sonarr:4.0"
    );
}

#[test]
fn load_image_overrides_absent_repo_means_no_entry() {
    temp_env::with_vars(
        [
            ("DEFAULT_IMAGE_LIDARR_REPO", None::<&str>),
            ("DEFAULT_IMAGE_LIDARR_TAG", None::<&str>),
        ],
        || {
            let (overrides, _legacy) = load_image_overrides();
            assert!(!overrides.contains_key("lidarr"));
        },
    );
}

#[test]
fn load_image_overrides_multiple_apps() {
    temp_env::with_vars(
        [
            ("DEFAULT_IMAGE_PROWLARR_REPO", Some("repo/prowlarr")),
            ("DEFAULT_IMAGE_PROWLARR_TAG", Some("latest")),
            ("DEFAULT_IMAGE_SABNZBD_REPO", Some("repo/sabnzbd")),
            ("DEFAULT_IMAGE_SABNZBD_TAG", Some("3.7")),
        ],
        || {
            let (overrides, _legacy) = load_image_overrides();
            assert!(overrides.contains_key("prowlarr"));
            assert!(overrides.contains_key("sabnzbd"));
            assert_eq!(overrides.get("prowlarr").unwrap().tag, "latest");
            assert_eq!(overrides.get("sabnzbd").unwrap().tag, "3.7");
        },
    );
}

#[test]
fn load_image_overrides_honors_every_app_type() {
    // Regression: the app set was once a hardcoded 10-entry list while the
    // Helm chart emits a DEFAULT_IMAGE_* pair for every `defaultImages` key
    // (all 15 AppTypes). Apps added later — bazarr, subgen, jellyfin, plex,
    // ssh-bastion — had their overrides silently dropped. Driven by
    // AppType::ALL now, so this covers all of them.
    let mut env = vec![];
    for app in AppType::ALL {
        env.push((
            format!("DEFAULT_IMAGE_{}_REPO", app.as_str().to_uppercase()),
            Some(format!("registry.internal/{}", app.as_str())),
        ));
        env.push((
            format!("DEFAULT_IMAGE_{}_TAG", app.as_str().to_uppercase()),
            None,
        ));
    }
    temp_env::with_vars(env, || {
        let (overrides, _legacy) = load_image_overrides();
        assert_eq!(
            overrides.len(),
            AppType::ALL.len(),
            "every AppType must be overrideable"
        );
        for app in AppType::ALL {
            let name = app.as_str();
            let spec = overrides.get(name).unwrap_or_else(|| {
                panic!("override missing for {name}");
            });
            assert_eq!(spec.repository, format!("registry.internal/{name}"));
        }
    });
}

#[test]
fn load_image_overrides_falls_back_to_legacy_overseerr_env_vars() {
    temp_env::with_vars(
        [
            ("DEFAULT_IMAGE_SEERR_REPO", None::<&str>),
            ("DEFAULT_IMAGE_SEERR_TAG", None::<&str>),
            (
                "DEFAULT_IMAGE_OVERSEERR_REPO",
                Some("registry.internal/mirror/overseerr"),
            ),
            ("DEFAULT_IMAGE_OVERSEERR_TAG", Some("1.35.0")),
        ],
        || {
            let (overrides, legacy) = load_image_overrides();
            let spec = overrides.get("seerr").expect("seerr override missing");
            assert_eq!(spec.repository, "registry.internal/mirror/overseerr");
            assert_eq!(spec.tag, "1.35.0");
            assert!(
                legacy.contains("seerr"),
                "seerr must be flagged as using the deprecated overseerr fallback so \
                 reconcile can surface a Warning Event (#534)"
            );
        },
    );
}

#[test]
fn load_image_overrides_prefers_seerr_env_vars_over_legacy_overseerr_ones() {
    temp_env::with_vars(
        [
            ("DEFAULT_IMAGE_SEERR_REPO", Some("ghcr.io/seerr-team/seerr")),
            ("DEFAULT_IMAGE_SEERR_TAG", Some("v3.4.1")),
            (
                "DEFAULT_IMAGE_OVERSEERR_REPO",
                Some("registry.internal/mirror/overseerr"),
            ),
            ("DEFAULT_IMAGE_OVERSEERR_TAG", Some("1.35.0")),
        ],
        || {
            let (overrides, legacy) = load_image_overrides();
            let spec = overrides.get("seerr").expect("seerr override missing");
            assert_eq!(spec.repository, "ghcr.io/seerr-team/seerr");
            assert_eq!(spec.tag, "v3.4.1");
            assert!(
                !legacy.contains("seerr"),
                "an explicit DEFAULT_IMAGE_SEERR_* override must not be flagged as legacy"
            );
        },
    );
}

#[test]
fn load_image_overrides_ignores_unknown_app_env_vars() {
    temp_env::with_vars(
        [
            ("DEFAULT_IMAGE_NOTANAPP_REPO", Some("repo/notanapp")),
            ("DEFAULT_IMAGE_NOTANAPP_TAG", Some("1.0")),
        ],
        || {
            let (overrides, _legacy) = load_image_overrides();
            assert!(!overrides.contains_key("notanapp"));
        },
    );
}

// ── load_image_overrides property tests (#548) ──

/// Builds the `DEFAULT_IMAGE_<APP>_REPO` / `_TAG` env vars for a subset of apps.
/// Each app gets an optional repo and an optional tag; `None` leaves the var unset.
/// The seerr/overseerr pair is handled by the caller, not here.
fn image_env_vars(
    apps: &[AppType],
    repos: &[Option<String>],
    tags: &[Option<String>],
) -> Vec<(String, Option<String>)> {
    let mut vars = vec![];
    for ((app, repo), tag) in apps.iter().zip(repos).zip(tags) {
        let name = app.as_str().to_uppercase();
        if let Some(r) = repo {
            vars.push((format!("DEFAULT_IMAGE_{name}_REPO"), Some(r.clone())));
        }
        if let Some(t) = tag {
            vars.push((format!("DEFAULT_IMAGE_{name}_TAG"), Some(t.clone())));
        }
    }
    vars
}

// ── load_image_overrides property tests (#548) ──
//
// These use `TestRunner` directly instead of the `proptest!` block macro, because
// `temp_env::with_vars` needs to wrap the assertions and the block macro does not
// support a `-> Result` return type on the test function.

/// An app with both halves set produces an override with exactly those values.
#[test]
fn prop_load_image_overrides_both_halves_set() {
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::default();
    let result = runner.run(
        &("[a-z0-9/._-]{1,20}", "[a-zA-Z0-9._-]{1,16}"),
        |(repo, tag)| {
            let apps = [AppType::Sonarr, AppType::Radarr, AppType::Lidarr];
            let repos = vec![Some(repo.clone()); apps.len()];
            let tags = vec![Some(tag.clone()); apps.len()];
            let vars = image_env_vars(&apps, &repos, &tags);
            temp_env::with_vars(
                vars,
                || -> Result<(), proptest::test_runner::TestCaseError> {
                    let (overrides, _legacy) = load_image_overrides();
                    for app in &apps {
                        let name = app.as_str();
                        let spec = overrides.get(name).unwrap_or_else(|| {
                            panic!("override missing for {name} when both halves are set")
                        });
                        proptest::prop_assert_eq!(&spec.repository, &repo);
                        proptest::prop_assert_eq!(&spec.tag, &tag);
                    }
                    Ok(())
                },
            )
        },
    );
    assert!(result.is_ok(), "{result:?}");
}

/// A repo without a tag produces an override with an empty tag (#38).
#[test]
fn prop_load_image_overrides_repo_without_tag() {
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::default();
    let result = runner.run(&"[a-z0-9/._-]{1,20}", |repo| {
        let apps = [AppType::Sonarr];
        let repos = vec![Some(repo.clone())];
        let tags = vec![None];
        let vars = image_env_vars(&apps, &repos, &tags);
        temp_env::with_vars(
            vars,
            || -> Result<(), proptest::test_runner::TestCaseError> {
                let (overrides, _legacy) = load_image_overrides();
                let spec = overrides.get("sonarr").expect("repo-only override missing");
                proptest::prop_assert_eq!(&spec.repository, &repo);
                proptest::prop_assert!(spec.tag.is_empty(), "an unset tag must be empty");
                Ok(())
            },
        )
    });
    assert!(result.is_ok(), "{result:?}");
}

/// A tag without a repo produces no override.
#[test]
fn prop_load_image_overrides_tag_without_repo() {
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::default();
    let result = runner.run(&"[a-zA-Z0-9._-]{1,16}", |tag| {
        let apps = [AppType::Sonarr];
        let repos = vec![None];
        let tags = vec![Some(tag)];
        let vars = image_env_vars(&apps, &repos, &tags);
        temp_env::with_vars(
            vars,
            || -> Result<(), proptest::test_runner::TestCaseError> {
                let (overrides, _legacy) = load_image_overrides();
                proptest::prop_assert!(
                    !overrides.contains_key("sonarr"),
                    "a tag without a repo must not produce an override"
                );
                Ok(())
            },
        )
    });
    assert!(result.is_ok(), "{result:?}");
}

/// Explicit `DEFAULT_IMAGE_SEERR_*` vars win over the legacy fallback.
#[test]
fn prop_load_image_overrides_seerr_wins_over_legacy() {
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::default();
    let result = runner.run(
        &(
            "[a-z0-9/._-]{1,20}",
            "[a-zA-Z0-9._-]{1,16}",
            "[a-z0-9/._-]{1,20}",
            "[a-zA-Z0-9._-]{1,16}",
        ),
        |(seerr_repo, seerr_tag, legacy_repo, legacy_tag)| {
            temp_env::with_vars(
                [
                    ("DEFAULT_IMAGE_SEERR_REPO", Some(seerr_repo.as_str())),
                    ("DEFAULT_IMAGE_SEERR_TAG", Some(seerr_tag.as_str())),
                    ("DEFAULT_IMAGE_OVERSEERR_REPO", Some(legacy_repo.as_str())),
                    ("DEFAULT_IMAGE_OVERSEERR_TAG", Some(legacy_tag.as_str())),
                ],
                || -> Result<(), proptest::test_runner::TestCaseError> {
                    let (overrides, legacy) = load_image_overrides();
                    let spec = overrides.get("seerr").expect("seerr override missing");
                    proptest::prop_assert_eq!(&spec.repository, &seerr_repo);
                    proptest::prop_assert_eq!(&spec.tag, &seerr_tag);
                    proptest::prop_assert!(
                        !legacy.contains("seerr"),
                        "an explicit seerr override must not be flagged as legacy"
                    );
                    Ok(())
                },
            )
        },
    );
    assert!(result.is_ok(), "{result:?}");
}

/// When only the legacy vars are set, the fallback produces a seerr override.
#[test]
fn prop_load_image_overrides_legacy_fallback_when_seerr_absent() {
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::default();
    let result = runner.run(
        &("[a-z0-9/._-]{1,20}", "[a-zA-Z0-9._-]{1,16}"),
        |(legacy_repo, legacy_tag)| {
            temp_env::with_vars(
                [
                    ("DEFAULT_IMAGE_SEERR_REPO", None::<&str>),
                    ("DEFAULT_IMAGE_SEERR_TAG", None::<&str>),
                    ("DEFAULT_IMAGE_OVERSEERR_REPO", Some(legacy_repo.as_str())),
                    ("DEFAULT_IMAGE_OVERSEERR_TAG", Some(legacy_tag.as_str())),
                ],
                || -> Result<(), proptest::test_runner::TestCaseError> {
                    let (overrides, legacy) = load_image_overrides();
                    let spec = overrides
                        .get("seerr")
                        .expect("legacy seerr override missing");
                    proptest::prop_assert_eq!(&spec.repository, &legacy_repo);
                    proptest::prop_assert_eq!(&spec.tag, &legacy_tag);
                    proptest::prop_assert!(
                        legacy.contains("seerr"),
                        "a legacy-only override must be flagged as legacy"
                    );
                    Ok(())
                },
            )
        },
    );
    assert!(result.is_ok(), "{result:?}");
}

proptest::proptest! {
    /// Each app gets an override exactly when its repository is set, and the legacy Overseerr
    /// pair applies only when Seerr has none.
    #[test]
    fn load_image_overrides_handles_every_combination_of_env_vars(
        // One `(repository, tag)` pair for each app, then the legacy Overseerr pair.
        pairs in proptest::collection::vec(
            (
                proptest::option::of("[a-z/]{0,6}"),
                proptest::option::of("[a-z0-9.]{0,6}"),
            ),
            AppType::ALL.len() + 1,
        ),
    ) {
        let names: Vec<String> = AppType::ALL
            .iter()
            .map(|a| a.as_str().to_uppercase())
            .chain(["OVERSEERR".to_owned()])
            .collect();
        let vars: Vec<(String, Option<String>)> = names
            .iter()
            .zip(&pairs)
            .flat_map(|(name, (repo, tag))| {
                [
                    (format!("DEFAULT_IMAGE_{name}_REPO"), repo.clone()),
                    (format!("DEFAULT_IMAGE_{name}_TAG"), tag.clone()),
                ]
            })
            .collect();

        let (overrides, legacy) = temp_env::with_vars(vars, load_image_overrides);

        let expected = |(repo, tag): &(Option<String>, Option<String>)| {
            repo.clone().map(|r| (r, tag.clone().unwrap_or_default()))
        };
        let old = pairs.last().and_then(expected);
        for (app, pair) in AppType::ALL.iter().zip(&pairs) {
            let fallback = (app.as_str() == "seerr").then(|| old.clone()).flatten();
            let want = expected(pair).or_else(|| fallback.clone());
            let got = overrides
                .get(app.as_str())
                .map(|s| (s.repository.clone(), s.tag.clone()));
            proptest::prop_assert_eq!(got, want, "{}", app.as_str());
            proptest::prop_assert_eq!(
                legacy.contains(app.as_str()),
                expected(pair).is_none() && fallback.is_some()
            );
        }
        proptest::prop_assert!(!overrides.contains_key("overseerr"));
    }
}

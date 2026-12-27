# Design: Cleanuparr cleanup rules in the CRD

Issue: [#971](https://github.com/phaedrus1992/servarr-operator/issues/971) · v1.5.0

Status: written 2026-12-15, with the implementation in the same pull request as #785 and #792.

## Problem

The four enable flags of #792 are not enough.
A Cleanuparr job that is on, with no rules, runs and removes nothing.
The owner measured this on Cleanuparr 2.10.5: the queue cleaner had `failedImport.maxStrikes: 0`, no stall rules, no slow rules, and no strikes for downloads that wait for metadata. The download cleaner had no seeding rules.
Sonarr held 33 blocked imports, and Cleanuparr removed none of them.

## Public configuration

All fields sit under `appConfig.cleanuparr`, beside the fields of #792.
A field that the spec leaves out takes the default below.
The same rule as #792 holds: when `appConfig.cleanuparr` is absent, the operator writes nothing.

```yaml
appConfig:
  cleanuparr:
    queueCleaner:
      failedImport:
        maxStrikes: 12            # 0 turns it off; else at least 3
        patternMode: Exclude      # Exclude with no pattern matches every failed import
        patterns: []
        ignorePrivate: true
        deletePrivate: false
        skipIfNotFoundInClient: true
      downloadingMetadataMaxStrikes: 12
      stallRules: [{name: operator-stall, maxStrikes: 24}]   # the default; [] keeps none
      slowRules: [{name: operator-slow, maxStrikes: 24, maxTimeHours: 72}]
    arrFailedImportMaxStrikes: {sonarr: 12, radarr: 12}      # unset leaves the *arr setting alone
    downloadCleaner:
      seedingRules: []
      deadTorrents: []
      unlinked: []
```

### Defaults and the reason for each

Cleanuparr counts one strike for each run of a job.
The queue cleaner runs every 5 minutes by default, so 12 strikes is about one hour, and 24 strikes is about two hours.
The operator does not change the schedule.

- **Failed import, 12 strikes.** A blocked import often waits for a person for a short time. One hour gives time for that and still removes a stuck item the same day.
- **Exclude mode with no pattern.** Cleanuparr removes every failed import. This is the case in the owner data (blocked imports that match a series by ID).
- **Private torrents are ignored** (`ignorePrivate: true`, `deletePrivate: false`). A removal can cost a ratio on a private tracker, so the operator never removes one by default.
- **Metadata strikes, 12.** A magnet that gets no metadata for an hour does not recover (#420).
- **Stall rule, 24 strikes, public torrents, 0 to 100 percent, strikes reset on progress.** A download that has not moved for two hours is stuck.
- **Slow rule, 24 strikes, a total time over 72 hours, public torrents.** A download that needs more than three days at its current speed for two hours is not worth the wait.
- **No seeding rule, dead-torrent rule, or unlinked rule by default.** Each needs the categories of the *arr apps, and the operator cannot know them. A rule that matches nothing is not a default. The documentation gives an example.
- **Seeding rule values when a rule is set:** `maxRatio: 2.0` (the Transmission default of this operator), `minSeedTimeHours: 0`, `maxSeedTimeHours: 168`, `deleteSourceFiles: true`, public torrents.
- **Dead-torrent rule values when a rule is set:** `maxStrikes: 24` (one run each hour, so one day), target category `cleanuparr-dead`.
- **Unlinked rule values when a rule is set:** target category `cleanuparr-unlinked`.

## Rule ownership

A rule is a record in Cleanuparr, with an id.
The operator owns a rule that it made, and records its id (#979).
The record is the key `ownership` of the ConfigMap `<app>-rule-ids`, which the Cleanuparr app owns.
Before a create, the record holds the name of the rule, so a run that stops after the create does not lose it.
The next read of the list changes the name to the id.
For a dead-torrent or unlinked entry, the record holds the download client id.

The app status holds a second copy, in `cleanuparrRuleRecord` (#1104).
When the ConfigMap is gone, the operator makes it again from that copy.
The copy has its own field manager, because a server-side apply of the other status fields would remove it.
The ConfigMap stays the first source, so a repair of the ConfigMap has effect.

Cleanuparr keeps a stall or slow rule name unique, and compares it without case.
It allows two seeding rules with one name on a client.
A rule in the spec whose name belongs to a rule that the operator did not make is a conflict.
The operator does not write that rule, and `CleanuparrConfigReady` is `False` with reason `ConfigurationRequired`.
The dead-torrent and unlinked settings have no name, so the spec entry for a client takes them over.

A rule that the operator made and that leaves the spec is turned off, and is not deleted.
A stall rule, a slow rule, a dead-torrent entry, and an unlinked entry get `enabled: false`.
Cleanuparr has no `enabled` field on a Transmission seeding rule.
The operator sets its categories to `servarr-operator-disabled`, which matches no torrent, and sets `deleteSourceFiles: false`.
The rule returns to its settings when it returns to the spec.

A `transmissionRef` that names no one saved client can be any client.
A seeding rule whose name such a ref holds in the spec is not turned off.
The dead-torrent turn-offs wait until each dead-torrent ref resolves, and the unlinked turn-offs do the same.
When two saved clients have the name of one cleaner ref, no cleaner ref counts as resolved.
After a dead-torrent or unlinked entry is off, the record drops the client, so later settings of the user stay.

The record ConfigMap has the label `servarr.dev/rule-record`, which the ConfigMap watch excludes.
A delete of the ConfigMap is repaired from the status copy. With no copy, the operator reports its earlier rules as yours.

The `PUT` replaces the whole rule, so the operator sends the rule as Cleanuparr returned it, with its own fields changed. A field that the spec does not name keeps its value.
A seeding rule belongs to a Transmission download client.

## Writes

The settings of the queue cleaner (`failedImport`, `downloadingMetadataMaxStrikes`) are fields of the same document as `enabled`.
The operator writes the document with the new fields first, and the `enabled` flag in a later write, as for the blocklist of #792.
Every rule write is a non-destructive configuration write. It belongs to the step that runs after the prerequisite checks of #792, and before the enable flags.
A turn-off of a rule that left the spec runs with the explicit disables, before the prerequisite checks.
A feature that the spec turns off gets no rule write, because a cleaner that is off runs no rule. Queue rules, the failed-import settings, and the per-*arr strikes follow `queueCleanerEnabled`. Seeding, dead-torrent, and unlinked rules follow `downloadCleanerEnabled`.
A reference to a Transmission app that has no saved download client is `ConfigurationRequired`, as for the orphaned-files scan.

## Readback

After the writes, the operator reads every section and every rule list again, and builds the same plan from that state.
A plan that still holds a write means that Cleanuparr does not hold the settings. The reason is `ReadbackMismatch`, and the message names the sections.
This covers every rule field with one check and no second list of expected values.

## Admission rules

- `maxStrikes` of a rule, of the dead-torrent rule, and of the failed-import settings is 0 (failed import only) or at least 3.
- A rule name is not empty, and it is unique in its list. A seeding rule name is unique for each `transmissionRef`.
- Completion percentages are 0 to 100, the maximum is above 0, and the maximum is not below the minimum.
- A slow rule has a minimum speed or a total time above 0.
- A seeding rule has at least one category, a ratio or a seed time that is not negative, and the values are -1 (off) or higher.
- The target category of a dead-torrent or unlinked rule is not one of its categories (compared without case).
- `arrFailedImportMaxStrikes` is -1, 0, or at least 3.
- A size or speed text is passed to Cleanuparr as written. The operator checks its length, that it holds no control character, and that it matches the format Cleanuparr accepts: a number followed by a space and one of KB, MB, or GB (case-insensitive). A value that does not match is rejected at admission.

## Not in this version

The errored-download settings, the content type of a rule, the tag and tracker filters of a seeding rule, the action of a seeding rule, and the other download clients are not set by the operator.
A rule that already holds these keeps their values.

## Verified upstream source

Cleanuparr v2.11.3: `QueueRulesController` (`/api/queue-rules/stall` and `/slow`), `SeedingRulesController` (`/api/seeding-rules/{downloadClientId}` and `/{id}`), `DeadTorrentConfigController` (`/api/dead-torrent-config/{downloadClientId}`), `UnlinkedConfigController` (`/api/unlinked-config/{downloadClientId}`), `QueueCleanerConfigController`, and `ArrConfigController` (`PUT /api/configuration/{kind}` with `failedImportMaxStrikes`).

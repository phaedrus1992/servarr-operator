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
The operator owns a rule by its name, as Cleanuparr treats a name as unique and compares it without case.
The operator makes a rule that does not exist, and changes a rule with the same name.
The `PUT` replaces the whole rule, so the operator sends the rule as Cleanuparr returned it, with its own fields changed. A field that the spec does not name keeps its value.
The operator never deletes a rule. A rule that leaves the spec stays in Cleanuparr for the user to remove, as for the download clients of #793.
A seeding rule belongs to a Transmission download client, and its name is unique for that client.

## Writes

The settings of the queue cleaner (`failedImport`, `downloadingMetadataMaxStrikes`) are fields of the same document as `enabled`.
The operator writes the document with the new fields first, and the `enabled` flag in a later write, as for the blocklist of #792.
Every rule write is a non-destructive configuration write. It belongs to the step that runs after the prerequisite checks of #792, and before the enable flags.
A feature that the spec turns off gets no rule write. Queue rules, the failed-import settings, and the per-*arr strikes follow `queueCleanerEnabled`. Seeding, dead-torrent, and unlinked rules follow `downloadCleanerEnabled`.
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

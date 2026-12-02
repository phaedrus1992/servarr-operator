# Design: Retire the manual download-cleanup CronJob

Issue: [#791](https://github.com/phaedrus1992/servarr-operator/issues/791)

Milestone: v1.5.0

Status: reviewed specification, 2026-12-01

## Outcome and dependencies

This is a deployment migration specification, not permission for the operator to delete arbitrary CronJobs. Retire the named `download-cleanup` job only after Cleanuparr covers the required cases. Prerequisites are working bootstrap (#785), feature settings (#792), download-client registration (#793), and appropriate persistent storage (#820). #489 is an alternative cleanup owner, not a second destructive service to run alongside Cleanuparr.

## Comparison contract

Record cluster/context, namespace, CronJob UID, manifest, active Job UIDs, mounted claims and roots, schedule, 72-hour complete and 120-hour incomplete rules. Export the manifest before changes. Confirm the intended object by UID before every mutation. Do not edit a similarly named job in another namespace or adopt it as an operator child.

Keep the legacy object available for rollback, but suspend destructive execution during comparison; active Jobs must finish safely or be explicitly stopped. Replace its age predicate with a separate read-only inventory command with no delete flags. Run Cleanuparr in observation/quarantine mode with purge and destructive queue actions disabled during the initial comparison. The previous draft's instruction to keep both deleting was incompatible with proving coverage and risked hiding candidates by deleting them first.

Observe at least seven consecutive days with successful daily inventories, covering both retention thresholds and one full schedule cycle. Reset the window after a material configuration or storage change. Compare **intents**, not identical candidate sets: files still claimed by active/seeding torrents are expected exclusions from the unsafe old age-only rule. Classify each difference as protected reference, retention mismatch, unsupported path/client, or unexplained. Any unsupported/unexplained required case blocks retirement.

## Cutover and rollback

Before enabling Cleanuparr destructive features, record its selected roots, client identities, blacklist policy, retention/quarantine policy, and successful connection tests. Require exactly one destructive owner. Keep the old CronJob suspended through one further seven-day observation period, then remove it using its recorded UID precondition and remove only its owned completed Jobs. Preserve the export and comparison report in the deployment change record, excluding credentials and personal media titles.

On failure, disable Cleanuparr destructive features first. Rollback restores scheduling only after the old script has gained active-reference protection; do not restore unsafe age-only deletion as a default recovery action. Restore data from backup if necessary; recreating the CronJob does not restore deleted data.

## Acceptance evidence

The change record contains inventory and run timestamps, active-reference fixtures, explained mismatches, ownership choice, final suspended/deleted object states, and rollback instructions. Missing APIs or failed inventories count as gaps, not evidence of no work. Documentation-only completion cannot claim this live migration has occurred.

//! Find the items that an arr app downloads again and again (#841).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use k8s_openapi::jiff::Timestamp;
use serde::{Deserialize, Serialize};
use servarr_api::HistoryRecord;

/// The most evidence records that one report entry holds.
const MAX_EVIDENCE: usize = 5;
/// The longest title that a report holds.
const MAX_TITLE: usize = 200;
const MAX_EVENT_NAME: usize = 64;

/// Why an item was grabbed again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum LoopKind {
    Failed,
    Upgrade,
    Reject,
    Mixed,
    Unknown,
}

impl LoopKind {
    pub(super) const ALL: [Self; 5] = [
        Self::Failed,
        Self::Upgrade,
        Self::Reject,
        Self::Mixed,
        Self::Unknown,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Upgrade => "upgrade",
            Self::Reject => "reject",
            Self::Mixed => "mixed",
            Self::Unknown => "unknown",
        }
    }
}

/// One history record that supports an entry. It holds no message or path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Evidence {
    pub(super) event: String,
    pub(super) date: String,
}

/// One item that reached the grab threshold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LoopEntry {
    pub(super) content_id: i32,
    pub(super) title: String,
    pub(super) kind: LoopKind,
    pub(super) grabs: usize,
    pub(super) first_grab: String,
    pub(super) last_grab: String,
    pub(super) evidence: Vec<Evidence>,
}

/// The grabs, with one entry for the rows that describe one download.
///
/// A torrent keeps its download id when it is grabbed again. So a failure, a deletion, or an
/// import ends a download, and the next grab counts. A row with no download id stands alone.
fn distinct_grabs<'a>(events: &[&'a HistoryRecord]) -> Vec<&'a HistoryRecord> {
    let mut active = BTreeSet::new();
    let mut grabs = Vec::new();
    for record in events {
        if record.event == "grabbed" {
            let id = record.download_id.as_deref();
            if id.is_none_or(|d| active.insert(d)) {
                grabs.push(*record);
            }
        } else if cause(record).is_some() || record.event.ends_with("Imported") {
            active.clear();
        }
    }
    grabs
}

/// Text from an indexer or an app, without the characters that change how it is shown.
fn clean(text: &str, max: usize) -> String {
    let hidden = |c: char| {
        matches!(
            c,
            '\u{061C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
    };
    text.chars()
        .filter(|c| !c.is_control() && !hidden(*c))
        .take(max)
        .collect()
}

fn time_of(record: &HistoryRecord) -> Timestamp {
    record.date.parse().unwrap_or(Timestamp::MIN)
}

/// The records that are not a grab and that explain why the next grab happened.
fn cause(record: &HistoryRecord) -> Option<LoopKind> {
    match record.event.as_str() {
        "downloadFailed" => Some(LoopKind::Failed),
        "downloadIgnored" | "albumImportIncomplete" => Some(LoopKind::Reject),
        "episodeFileDeleted" | "movieFileDeleted" | "trackFileDeleted" => record
            .reason
            .as_deref()
            .is_some_and(|r| r.eq_ignore_ascii_case("upgrade"))
            .then_some(LoopKind::Upgrade),
        _ => None,
    }
}

/// The items with at least `minimum` distinct grabs, the most grabbed first.
///
/// `records` holds only the window that the caller asked about.
pub(super) fn find_loops(records: &[HistoryRecord], minimum: usize) -> Vec<LoopEntry> {
    let mut items: BTreeMap<i32, Vec<&HistoryRecord>> = BTreeMap::new();
    for record in records {
        items.entry(record.content_id).or_default().push(record);
    }
    let mut entries: Vec<LoopEntry> = items
        .into_iter()
        .filter_map(|(content_id, events)| entry(content_id, events, minimum))
        .collect();
    entries.sort_by(|a, b| {
        (Reverse(a.grabs), Reverse(&a.last_grab), a.content_id).cmp(&(
            Reverse(b.grabs),
            Reverse(&b.last_grab),
            b.content_id,
        ))
    });
    entries
}

fn entry(content_id: i32, mut events: Vec<&HistoryRecord>, minimum: usize) -> Option<LoopEntry> {
    // Text order differs from time order when the fraction digits vary.
    events.sort_by_key(|r| (time_of(r), r.id));
    let grabs = distinct_grabs(&events);
    if grabs.len() < minimum {
        return None;
    }
    let (first, last) = (grabs.first()?, grabs.last()?);
    // Only what happened between the first and the last grab can explain a grab.
    let causes: BTreeSet<LoopKind> = events
        .iter()
        .filter(|r| (time_of(first)..=time_of(last)).contains(&time_of(r)))
        .filter_map(|r| cause(r))
        .collect();
    let kind = match (causes.len(), causes.first()) {
        (0, _) | (_, None) => LoopKind::Unknown,
        (1, Some(only)) => *only,
        _ => LoopKind::Mixed,
    };
    let skip = events.len().saturating_sub(MAX_EVIDENCE);
    Some(LoopEntry {
        content_id,
        title: clean(&last.title, MAX_TITLE),
        kind,
        grabs: grabs.len(),
        first_grab: first.date.clone(),
        last_grab: last.date.clone(),
        evidence: events
            .iter()
            .skip(skip)
            .map(|r| Evidence {
                event: clean(&r.event, MAX_EVENT_NAME),
                date: r.date.clone(),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn record(id: i32, content: i32, event: &str, download: &str) -> HistoryRecord {
        HistoryRecord {
            id,
            content_id: content,
            event: event.into(),
            date: format!("2026-01-{:02}T00:00:00Z", id),
            download_id: (!download.is_empty()).then(|| download.into()),
            title: format!("item {content}"),
            reason: event.ends_with("FileDeleted").then(|| "Upgrade".into()),
        }
    }

    fn kind_with(between: &str) -> LoopKind {
        let records = [
            record(1, 7, "grabbed", "a"),
            record(2, 7, between, "a"),
            record(3, 7, "grabbed", "b"),
            record(4, 7, "grabbed", "c"),
        ];
        find_loops(&records, 3)[0].kind
    }

    #[test]
    fn classifies_by_what_happened_between_the_grabs() {
        assert_eq!(kind_with("downloadFailed"), LoopKind::Failed);
        assert_eq!(kind_with("episodeFileDeleted"), LoopKind::Upgrade);
        assert_eq!(kind_with("downloadIgnored"), LoopKind::Reject);
        assert_eq!(kind_with("downloadFolderImported"), LoopKind::Unknown);
    }

    #[test]
    fn a_release_grabbed_again_after_a_failure_counts_again() {
        let records = [
            record(1, 7, "grabbed", "a"),
            record(2, 7, "downloadFailed", "a"),
            record(3, 7, "grabbed", "a"),
            record(4, 7, "downloadFailed", "a"),
            record(5, 7, "grabbed", "a"),
        ];
        let entries = find_loops(&records, 3);
        assert_eq!(entries[0].grabs, 3);
        assert_eq!(entries[0].kind, LoopKind::Failed);
    }

    #[test]
    fn two_causes_are_mixed() {
        let records = [
            record(1, 7, "grabbed", "a"),
            record(2, 7, "downloadFailed", "a"),
            record(3, 7, "grabbed", "b"),
            record(4, 7, "downloadIgnored", "b"),
            record(5, 7, "grabbed", "c"),
        ];
        assert_eq!(find_loops(&records, 3)[0].kind, LoopKind::Mixed);
    }

    #[test]
    fn repeated_rows_and_manual_failures_are_not_grabs() {
        let records = [
            record(1, 7, "grabbed", "a"),
            record(2, 7, "grabbed", "a"),
            record(3, 7, "downloadFailed", "a"),
            record(4, 7, "downloadFailed", "a"),
        ];
        assert!(find_loops(&records, 2).is_empty());
    }

    #[test]
    fn orders_by_time_and_removes_control_characters() {
        let mut records = [record(1, 7, "grabbed", "a"), record(2, 7, "grabbed", "b")];
        records[0].date = "2026-01-01T00:00:00.5Z".into();
        records[1].date = "2026-01-01T00:00:00Z".into();
        records[0].title = "bad\u{1b}[31m\n\u{202e}\u{061c}\u{2028}title".into();
        let entry = &find_loops(&records, 2)[0];
        assert_eq!(entry.first_grab, "2026-01-01T00:00:00Z");
        assert_eq!(entry.title, "bad[31mtitle");
    }

    #[test]
    fn a_report_bounds_the_evidence_and_the_title() {
        let mut records: Vec<HistoryRecord> = (1..=9)
            .map(|i| record(i, 7, "grabbed", &i.to_string()))
            .collect();
        records[8].title = "x".repeat(1000);
        let entry = &find_loops(&records, 3)[0];
        assert_eq!(entry.evidence.len(), MAX_EVIDENCE);
        assert_eq!(entry.title.len(), MAX_TITLE);
    }

    proptest! {
        /// A second row for one download does not add a grab.
        #[test]
        fn a_repeated_grab_row_changes_no_count(downloads in prop::collection::vec("[a-d]", 2..6)) {
            let mut records: Vec<HistoryRecord> = downloads
                .iter()
                .zip(1..)
                .map(|(d, id)| record(id, 1, "grabbed", d))
                .collect();
            let before = find_loops(&records, 2);
            let mut copy = records[0].clone();
            copy.id = 20;
            records.push(copy);
            let after = find_loops(&records, 2);
            prop_assert_eq!(
                before.first().map(|e| (e.grabs, e.first_grab.clone(), e.last_grab.clone())),
                after.first().map(|e| (e.grabs, e.first_grab.clone(), e.last_grab.clone()))
            );
        }

        /// Every entry reached the threshold, and the order does not depend on the input.
        #[test]
        fn entries_reach_the_threshold_in_a_stable_order(
            rows in prop::collection::vec((0..5i32, 0..3usize, "[a-c]?"), 0..25),
            minimum in 2..5usize,
        ) {
            let events = ["grabbed", "downloadFailed", "downloadIgnored"];
            let records: Vec<HistoryRecord> = rows
                .iter()
                .zip(1..)
                .map(|((content, event, download), id)| {
                    record(id, *content, events[*event], download)
                })
                .collect();
            let found = find_loops(&records, minimum);
            prop_assert!(found.iter().all(|e| e.grabs >= minimum));
            prop_assert!(found.windows(2).all(|w| w[0].grabs >= w[1].grabs));
            let mut reversed = records.clone();
            reversed.reverse();
            prop_assert_eq!(find_loops(&reversed, minimum), found);
        }
    }
}

//! Find the items that an arr app downloads again and again (#841).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use servarr_api::HistoryRecord;

/// The most evidence records that one report entry holds.
const MAX_EVIDENCE: usize = 5;
/// The longest title that a report holds.
const MAX_TITLE: usize = 200;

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
    events.sort_by(|a, b| (&a.date, a.id).cmp(&(&b.date, b.id)));
    // Two rows for one download are one grab. A row with no download id stands alone.
    let mut downloads = BTreeSet::new();
    let grabs: Vec<&&HistoryRecord> = events
        .iter()
        .filter(|r| r.event == "grabbed")
        .filter(|r| {
            r.download_id
                .as_ref()
                .is_none_or(|d| downloads.insert(d.clone()))
        })
        .collect();
    if grabs.len() < minimum {
        return None;
    }
    let (first, last) = (grabs.first()?, grabs.last()?);
    // Only what happened between the first and the last grab can explain a grab.
    let causes: BTreeSet<LoopKind> = events
        .iter()
        .filter(|r| r.date >= first.date && r.date <= last.date)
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
        title: last.title.chars().take(MAX_TITLE).collect(),
        kind,
        grabs: grabs.len(),
        first_grab: first.date.clone(),
        last_grab: last.date.clone(),
        evidence: events
            .iter()
            .skip(skip)
            .map(|r| Evidence {
                event: r.event.clone(),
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

//! The cron schedule of a backup.

/// Normalize a backup cron schedule to the 6-field form the `cron` crate
/// requires. The documented/standard format is 5-field (e.g. `0 3 * * *`), so a
/// `0` seconds field is prepended when the expression has 5 fields; 6- and
/// 7-field expressions pass through unchanged.
pub(crate) fn normalize_backup_schedule(expr: &str) -> String {
    let expr = expr.trim();
    if expr.split_whitespace().count() == 5 {
        format!("0 {expr}")
    } else {
        expr.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn normalize_backup_schedule_pads_standard_five_field_cron() {
        // 5-field standard cron gets a "0" seconds field, then parses under the
        // `cron` crate (which rejects bare 5-field input).
        let normalized = normalize_backup_schedule("0 3 * * *");
        assert_eq!(normalized, "0 0 3 * * *");
        assert!(cron::Schedule::from_str(&normalized).is_ok());
        // Surrounding whitespace is trimmed before padding.
        assert_eq!(normalize_backup_schedule("  0 3 * * *  "), "0 0 3 * * *");
        // 6- and 7-field expressions pass through unchanged.
        assert_eq!(normalize_backup_schedule("0 0 3 * * *"), "0 0 3 * * *");
        assert_eq!(
            normalize_backup_schedule("0 0 3 * * * 2099"),
            "0 0 3 * * * 2099"
        );
        // Fewer than 5 fields is left as-is and rejected downstream by the parser.
        assert_eq!(normalize_backup_schedule("0 3 * *"), "0 3 * *");
        assert!(cron::Schedule::from_str(&normalize_backup_schedule("0 3 * *")).is_err());
        // Whitespace-only normalizes to empty (caller's guard treats it as unset).
        assert_eq!(normalize_backup_schedule("   "), "");
    }

    mod properties {
        use proptest::prelude::*;

        use super::*;

        /// An expression of 1 to 8 fields, with random blanks around and between the fields.
        fn arb_expression() -> impl Strategy<Value = (usize, String)> {
            (
                prop::collection::vec("[0-9*]{1,3}", 1..9),
                " {0,3}",
                " {1,3}",
            )
                .prop_map(|(fields, pad, gap)| {
                    (fields.len(), format!("{pad}{}{pad}", fields.join(&gap)))
                })
        }

        proptest! {
            #[test]
            fn normalizing_twice_gives_the_same_text((_, text) in arb_expression()) {
                let once = normalize_backup_schedule(&text);
                prop_assert_eq!(normalize_backup_schedule(&once), once);
            }

            #[test]
            fn five_fields_gain_one_and_other_counts_keep_theirs((count, text) in arb_expression()) {
                let fields = normalize_backup_schedule(&text).split_whitespace().count();
                prop_assert_eq!(fields, if count == 5 { 6 } else { count });
            }
        }
    }
}

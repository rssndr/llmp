use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::findings::add_ms;
use crate::measured::Measured;
use crate::report::CauseTotal;
use crate::table::Row;

const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowKind {
    Day,
    Week,
    Month,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowRollup {
    pub kind: WindowKind,
    pub label: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub partial: bool,
    pub rows: u64,
    pub sessions: u64,
    pub prefill_ms: Option<Measured<f64>>,
    pub lost_ms: Option<Measured<f64>>,
    pub lost_tokens: u64,
    pub lost_share: Option<f64>,
    pub by_cause: BTreeMap<String, CauseTotal>,
}

struct Bucket {
    start_ms: i64,
    end_ms: i64,
    label: String,
}

pub(crate) fn rollups(rows: &[Row], kind: WindowKind) -> Vec<WindowRollup> {
    let (Some(min_ms), Some(max_ms)) = (
        rows.iter().map(|row| row.t_start_ms).min(),
        rows.iter().map(|row| row.t_start_ms).max(),
    ) else {
        return Vec::new();
    };
    let first = bucket_index(kind, min_ms);
    let last = bucket_index(kind, max_ms);
    let mut grouped: BTreeMap<i64, Vec<&Row>> = BTreeMap::new();
    for row in rows {
        grouped
            .entry(bucket_index(kind, row.t_start_ms))
            .or_default()
            .push(row);
    }
    let mut out = Vec::new();
    let mut index = first;
    while index <= last {
        let bucket = bucket_from_index(kind, index);
        match grouped.get(&index) {
            Some(bucket_rows) => out.push(rollup(kind, &bucket, bucket_rows, min_ms, max_ms)),
            None => out.push(rollup(kind, &bucket, &[], min_ms, max_ms)),
        }
        index += 1;
    }
    out
}

fn rollup(
    kind: WindowKind,
    bucket: &Bucket,
    rows: &[&Row],
    min_ms: i64,
    max_ms: i64,
) -> WindowRollup {
    let mut count = 0u64;
    let mut sessions = BTreeSet::new();
    let mut prefill_ms = None;
    let mut lost_ms = None;
    let mut lost_tokens = 0u64;
    let mut by_cause: BTreeMap<String, CauseTotal> = BTreeMap::new();
    for row in rows {
        count += 1;
        sessions.insert(row.session);
        if let Some(prefill) = row.counts.prefill_ms {
            prefill_ms = Some(add_ms(prefill_ms, prefill));
        }
        if !row.loss_measured {
            continue;
        }
        if let Some(prefill) = row.counts.prefill_ms {
            lost_ms = Some(add_ms(
                lost_ms,
                Measured {
                    value: 0.0,
                    source: prefill.source,
                },
            ));
        }
        for loss in [&row.lost_client, &row.lost_external].into_iter().flatten() {
            lost_tokens += u64::from(loss.tokens);
            let total = by_cause.entry(loss.cause.clone()).or_insert(CauseTotal {
                tokens: 0,
                ms: None,
                rows: 0,
            });
            total.tokens += u64::from(loss.tokens);
            total.rows += 1;
            if let Some(ms) = loss.ms {
                total.ms = Some(add_ms(total.ms, ms));
                lost_ms = Some(add_ms(lost_ms, ms));
            }
        }
    }
    let lost_share = match (lost_ms, prefill_ms) {
        (Some(lost), Some(prefill)) if prefill.value > 0.0 => Some(lost.value / prefill.value),
        _ => None,
    };
    WindowRollup {
        kind,
        label: bucket.label.clone(),
        start_ms: bucket.start_ms,
        end_ms: bucket.end_ms,
        partial: bucket.start_ms < min_ms || bucket.end_ms > max_ms,
        rows: count,
        sessions: sessions.len() as u64,
        prefill_ms,
        lost_ms,
        lost_tokens,
        lost_share,
        by_cause,
    }
}

fn bucket_index(kind: WindowKind, t_ms: i64) -> i64 {
    match kind {
        WindowKind::Day => t_ms.div_euclid(DAY_MS),
        WindowKind::Week => (t_ms.div_euclid(DAY_MS) + 3).div_euclid(7),
        WindowKind::Month => {
            let (year, month, _) = civil_from_days(t_ms.div_euclid(DAY_MS));
            year * 12 + (month - 1)
        }
    }
}

fn bucket_from_index(kind: WindowKind, index: i64) -> Bucket {
    match kind {
        WindowKind::Day => {
            let (year, month, day) = civil_from_days(index);
            Bucket {
                start_ms: index * DAY_MS,
                end_ms: (index + 1) * DAY_MS,
                label: format!("{year:04}-{month:02}-{day:02}"),
            }
        }
        WindowKind::Week => {
            let start_day = index * 7 - 3;
            let (year, month, day) = civil_from_days(start_day);
            Bucket {
                start_ms: start_day * DAY_MS,
                end_ms: (start_day + 7) * DAY_MS,
                label: format!("{year:04}-{month:02}-{day:02}"),
            }
        }
        WindowKind::Month => {
            let (year, month) = year_month(index);
            let (next_year, next_month) = year_month(index + 1);
            Bucket {
                start_ms: days_from_civil(year, month, 1) * DAY_MS,
                end_ms: days_from_civil(next_year, next_month, 1) * DAY_MS,
                label: format!("{year:04}-{month:02}"),
            }
        }
    }
}

fn year_month(index: i64) -> (i64, i64) {
    (index.div_euclid(12), index.rem_euclid(12) + 1)
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { y + 1 } else { y }, month, day)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measured::Source;
    use crate::normalize::{Api, Counts};
    use crate::table::{Composition, Loss, RowKind};

    const DAY_2026_12_01: i64 = 1_796_083_200_000;
    const DAY_2026_12_26: i64 = 1_798_243_200_000;
    const DAY_2026_12_27: i64 = 1_798_329_600_000;
    const DAY_2027_01_01: i64 = 1_798_761_600_000;
    const DAY_2027_02_01: i64 = 1_801_440_000_000;

    fn row(t_start_ms: i64, session: u32) -> Row {
        Row {
            id: 1,
            api: Api::OpenAiChat,
            model: "m".into(),
            client: "c".into(),
            t_start_ms,
            kind: RowKind::Turn,
            side_call_shape: None,
            session,
            conversation: Some(1),
            turn: Some(1),
            counts: Counts::default(),
            composition: Composition {
                system: Measured {
                    value: 0,
                    source: Source::Server,
                },
                tools: Measured {
                    value: 0,
                    source: Source::Server,
                },
                history: Measured {
                    value: 0,
                    source: Source::Server,
                },
                new_content: Measured {
                    value: 0,
                    source: Source::Server,
                },
            },
            linked_to: None,
            new_conversation: false,
            prefix_tokens: None,
            break_cause: None,
            compaction: false,
            predicted_reuse: None,
            observed_reuse: None,
            cause: None,
            lost_client: None,
            lost_external: None,
            side_calls_between: Vec::new(),
            other_conversations_between: Vec::new(),
            other_domains_between: Vec::new(),
            loss_measured: false,
        }
    }

    fn measured(value: f64, source: Source) -> Option<Measured<f64>> {
        Some(Measured { value, source })
    }

    #[test]
    fn civil_days_roundtrip() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(20_813), (2026, 12, 26));
        assert_eq!(days_from_civil(2026, 12, 26), 20_813);
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(days_from_civil(2024, 2, 29), 19_782);
        for days in -1000..=1000 {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
    }

    #[test]
    fn empty_rows_give_no_rollups() {
        assert!(rollups(&[], WindowKind::Day).is_empty());
        assert!(rollups(&[], WindowKind::Week).is_empty());
        assert!(rollups(&[], WindowKind::Month).is_empty());
    }

    #[test]
    fn day_bucket_across_utc_midnight() {
        let rows = vec![
            row(DAY_2026_12_26 + 3_600_000, 1),
            row(DAY_2026_12_27 + 3_600_000, 1),
        ];
        let out = rollups(&rows, WindowKind::Day);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].label, "2026-12-26");
        assert_eq!(out[0].start_ms, DAY_2026_12_26);
        assert_eq!(out[0].end_ms, DAY_2026_12_27);
        assert_eq!(out[0].rows, 1);
        assert_eq!(out[1].label, "2026-12-27");
        assert_eq!(out[1].start_ms, DAY_2026_12_27);
        assert_eq!(out[1].end_ms, DAY_2026_12_27 + DAY_MS);
        assert_eq!(out[1].rows, 1);
    }

    #[test]
    fn week_bucket_starts_on_monday() {
        let rows = vec![row(0, 1), row(6 * DAY_MS + 1, 1), row(7 * DAY_MS, 2)];
        let out = rollups(&rows, WindowKind::Week);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].label, "1969-12-29");
        assert_eq!(out[0].start_ms, -3 * DAY_MS);
        assert_eq!(out[0].end_ms, 4 * DAY_MS);
        assert_eq!(out[0].rows, 1);
        assert_eq!(out[1].label, "1970-01-05");
        assert_eq!(out[1].start_ms, 4 * DAY_MS);
        assert_eq!(out[1].end_ms, 11 * DAY_MS);
        assert_eq!(out[1].rows, 2);
    }

    #[test]
    fn month_label_and_boundaries() {
        let rows = vec![
            row(DAY_2026_12_01, 1),
            row(DAY_2026_12_26 + 5 * 3_600_000, 1),
            row(DAY_2027_01_01 + 10 * DAY_MS, 2),
        ];
        let out = rollups(&rows, WindowKind::Month);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].label, "2026-12");
        assert_eq!(out[0].start_ms, DAY_2026_12_01);
        assert_eq!(out[0].end_ms, DAY_2027_01_01);
        assert_eq!(out[0].end_ms - out[0].start_ms, 31 * DAY_MS);
        assert_eq!(out[0].rows, 2);
        assert_eq!(out[1].label, "2027-01");
        assert_eq!(out[1].start_ms, DAY_2027_01_01);
        assert_eq!(out[1].end_ms - out[1].start_ms, 31 * DAY_MS);
        assert_eq!(out[1].rows, 1);
    }

    #[test]
    fn empty_day_bucket_between_non_empty() {
        let rows = vec![
            row(DAY_2026_12_26 + 1, 1),
            row(DAY_2026_12_26 + 2 * DAY_MS + 1, 1),
        ];
        let out = rollups(&rows, WindowKind::Day);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].rows, 1);
        let middle = &out[1];
        assert_eq!(middle.label, "2026-12-27");
        assert_eq!(middle.rows, 0);
        assert_eq!(middle.sessions, 0);
        assert_eq!(middle.prefill_ms, None);
        assert_eq!(middle.lost_ms, None);
        assert_eq!(middle.lost_tokens, 0);
        assert_eq!(middle.lost_share, None);
        assert!(middle.by_cause.is_empty());
        assert_eq!(out[2].rows, 1);
    }

    #[test]
    fn empty_month_bucket_between_non_empty() {
        let rows = vec![row(DAY_2026_12_26 + 1, 1), row(DAY_2027_02_01 + 1, 1)];
        let out = rollups(&rows, WindowKind::Month);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].label, "2026-12");
        assert_eq!(out[0].rows, 1);
        assert_eq!(out[1].label, "2027-01");
        assert_eq!(out[1].rows, 0);
        assert_eq!(out[1].prefill_ms, None);
        assert_eq!(out[2].label, "2027-02");
        assert_eq!(out[2].start_ms, DAY_2027_02_01);
        assert_eq!(out[2].rows, 1);
    }

    #[test]
    fn partial_flags_on_edge_buckets() {
        let rows = vec![
            row(DAY_2026_12_26 + 12 * 3_600_000, 1),
            row(DAY_2026_12_26 + DAY_MS + 12 * 3_600_000, 1),
            row(DAY_2026_12_26 + 2 * DAY_MS + 12 * 3_600_000, 1),
        ];
        let out = rollups(&rows, WindowKind::Day);
        assert_eq!(out.len(), 3);
        assert!(out[0].partial);
        assert!(!out[1].partial);
        assert!(out[2].partial);

        let aligned = vec![row(DAY_2026_12_26, 1), row(DAY_2026_12_27, 1)];
        let out = rollups(&aligned, WindowKind::Day);
        assert!(!out[0].partial);
        assert!(out[1].partial);
    }

    #[test]
    fn lost_share_and_measured_loss() {
        let mut r = row(DAY_2026_12_26 + 1, 1);
        r.counts.prefill_ms = measured(1000.0, Source::Server);
        r.loss_measured = true;
        r.lost_client = Some(Loss {
            cause: "system_changed".into(),
            tokens: 100,
            ms: measured(250.0, Source::Server),
        });
        let out = rollups(&[r], WindowKind::Day);
        let rollup = &out[0];
        assert_eq!(rollup.prefill_ms, measured(1000.0, Source::Server));
        assert_eq!(rollup.lost_ms, measured(250.0, Source::Server));
        assert_eq!(rollup.lost_tokens, 100);
        assert_eq!(rollup.lost_share, Some(0.25));
        let cause = &rollup.by_cause["system_changed"];
        assert_eq!(cause.tokens, 100);
        assert_eq!(cause.rows, 1);
        assert_eq!(cause.ms, measured(250.0, Source::Server));
    }

    #[test]
    fn lost_share_none_when_prefill_not_positive() {
        let mut r = row(DAY_2026_12_26 + 1, 1);
        r.counts.prefill_ms = measured(0.0, Source::Server);
        r.loss_measured = true;
        r.lost_client = Some(Loss {
            cause: "side_call".into(),
            tokens: 10,
            ms: measured(5.0, Source::Server),
        });
        let out = rollups(&[r], WindowKind::Day);
        assert_eq!(out[0].lost_share, None);
        assert_eq!(out[0].lost_ms, measured(5.0, Source::Server));
    }

    #[test]
    fn unmeasured_loss_rows_are_ignored() {
        let mut r = row(DAY_2026_12_26 + 1, 1);
        r.counts.prefill_ms = measured(500.0, Source::Proxy);
        r.lost_client = Some(Loss {
            cause: "side_call".into(),
            tokens: 10,
            ms: measured(5.0, Source::Server),
        });
        let out = rollups(&[r], WindowKind::Day);
        let rollup = &out[0];
        assert_eq!(rollup.prefill_ms, measured(500.0, Source::Proxy));
        assert_eq!(rollup.lost_ms, None);
        assert_eq!(rollup.lost_tokens, 0);
        assert_eq!(rollup.lost_share, None);
        assert!(rollup.by_cause.is_empty());
    }

    #[test]
    fn by_cause_aggregation_keeps_weakest_source() {
        let mut a = row(DAY_2026_12_26 + 1, 1);
        a.counts.prefill_ms = measured(1000.0, Source::Server);
        a.loss_measured = true;
        a.lost_client = Some(Loss {
            cause: "system_changed".into(),
            tokens: 100,
            ms: measured(250.0, Source::Server),
        });
        a.lost_external = Some(Loss {
            cause: "side_call".into(),
            tokens: 50,
            ms: measured(100.0, Source::Estimate),
        });
        let mut b = row(DAY_2026_12_26 + 2, 1);
        b.counts.prefill_ms = measured(500.0, Source::Tokenizer);
        b.loss_measured = true;
        b.lost_client = Some(Loss {
            cause: "system_changed".into(),
            tokens: 40,
            ms: None,
        });
        let out = rollups(&[a, b], WindowKind::Day);
        let rollup = &out[0];
        assert_eq!(rollup.rows, 2);
        assert_eq!(rollup.prefill_ms, measured(1500.0, Source::Tokenizer));
        let system = &rollup.by_cause["system_changed"];
        assert_eq!(system.tokens, 140);
        assert_eq!(system.rows, 2);
        assert_eq!(system.ms, measured(250.0, Source::Server));
        let side = &rollup.by_cause["side_call"];
        assert_eq!(side.tokens, 50);
        assert_eq!(side.rows, 1);
        assert_eq!(side.ms, measured(100.0, Source::Estimate));
        assert_eq!(rollup.lost_tokens, 190);
        assert_eq!(rollup.lost_ms, measured(350.0, Source::Estimate));
        assert_eq!(rollup.lost_share, Some(350.0 / 1500.0));
    }

    #[test]
    fn session_spanning_two_buckets_counts_in_both() {
        let rows = vec![
            row(DAY_2026_12_26 + 12 * 3_600_000, 7),
            row(DAY_2026_12_26 + DAY_MS + 12 * 3_600_000, 7),
        ];
        let out = rollups(&rows, WindowKind::Day);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].rows, 1);
        assert_eq!(out[0].sessions, 1);
        assert_eq!(out[1].rows, 1);
        assert_eq!(out[1].sessions, 1);
    }

    #[test]
    fn distinct_sessions_counted_within_bucket() {
        let rows = vec![
            row(DAY_2026_12_26 + 1, 1),
            row(DAY_2026_12_26 + 2, 1),
            row(DAY_2026_12_26 + 3, 2),
        ];
        let out = rollups(&rows, WindowKind::Day);
        assert_eq!(out[0].rows, 3);
        assert_eq!(out[0].sessions, 2);
    }
}

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::findings::add_ms;
use crate::measured::{Measured, Source};
use crate::report::Window;
use crate::table::Row;

pub const USAGE_SUMMARY_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageSummary {
    pub v: u32,
    pub window: Option<Window>,
    pub models: Vec<ModelUsage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelUsage {
    pub model: String,
    pub requests: u64,
    pub ctx_tokens: Option<CtxPercentiles>,
    pub prefill_ms: Option<Measured<f64>>,
    pub decode_ms: Option<Measured<f64>>,
    pub prefill_share: Option<f64>,
    pub peak_parallel_conversations: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CtxPercentiles {
    pub p50: u32,
    pub p90: u32,
    pub p99: u32,
    pub max: u32,
    pub source: Source,
}

const DAY_MS: f64 = 86_400_000.0;

pub(crate) fn summarize(rows: &[Row]) -> UsageSummary {
    let window = match (
        rows.iter().map(|r| r.t_start_ms).min(),
        rows.iter().map(|r| r.t_start_ms).max(),
    ) {
        (Some(start_ms), Some(end_ms)) => Some(Window {
            start_ms,
            end_ms,
            days: (end_ms - start_ms) as f64 / DAY_MS,
        }),
        _ => None,
    };
    let mut models: BTreeMap<&str, ModelAcc> = BTreeMap::new();
    for row in rows {
        models.entry(row.model.as_str()).or_default().add(row);
    }
    UsageSummary {
        v: USAGE_SUMMARY_VERSION,
        window,
        models: models
            .into_iter()
            .map(|(model, acc)| acc.finish(model))
            .collect(),
    }
}

#[derive(Default)]
struct ModelAcc {
    requests: u64,
    ctx: Vec<(u32, Source)>,
    prefill_ms: Option<Measured<f64>>,
    decode_ms: Option<Measured<f64>>,
    conversations: BTreeMap<(u32, u32), ConvAcc>,
}

struct ConvAcc {
    first_ms: i64,
    last_ms: i64,
    duration: f64,
}

impl ModelAcc {
    fn add(&mut self, row: &Row) {
        self.requests += 1;
        if let Some(prompt) = row.counts.prompt_tokens {
            self.ctx.push((prompt.value, prompt.source));
        }
        if let Some(prefill) = row.counts.prefill_ms {
            self.prefill_ms = Some(add_ms(self.prefill_ms, prefill));
        }
        if let Some(decode) = row.counts.decode_ms {
            self.decode_ms = Some(add_ms(self.decode_ms, decode));
        }
        let Some(conversation) = row.conversation else {
            return;
        };
        let duration = match (row.counts.prefill_ms, row.counts.decode_ms) {
            (Some(prefill), Some(decode)) => prefill.value + decode.value,
            _ => 0.0,
        };
        let acc = self
            .conversations
            .entry((row.session, conversation))
            .or_insert(ConvAcc {
                first_ms: row.t_start_ms,
                last_ms: row.t_start_ms,
                duration,
            });
        acc.first_ms = acc.first_ms.min(row.t_start_ms);
        if row.t_start_ms >= acc.last_ms {
            acc.last_ms = row.t_start_ms;
            acc.duration = duration;
        }
    }

    fn finish(self, model: &str) -> ModelUsage {
        let prefill_share = match (self.prefill_ms, self.decode_ms) {
            (Some(prefill), Some(decode)) if prefill.value + decode.value > 0.0 => {
                Some(prefill.value / (prefill.value + decode.value))
            }
            _ => None,
        };
        ModelUsage {
            model: model.to_string(),
            requests: self.requests,
            ctx_tokens: ctx_percentiles(&self.ctx),
            prefill_ms: self.prefill_ms,
            decode_ms: self.decode_ms,
            prefill_share,
            peak_parallel_conversations: peak_parallel(&self.conversations),
        }
    }
}

fn ctx_percentiles(values: &[(u32, Source)]) -> Option<CtxPercentiles> {
    if values.is_empty() {
        return None;
    }
    let mut sorted: Vec<u32> = values.iter().map(|(value, _)| *value).collect();
    sorted.sort_unstable();
    let n = sorted.len() as u64;
    let rank = |pct: u64| (pct * n).div_ceil(100) as usize;
    Some(CtxPercentiles {
        p50: sorted[rank(50) - 1],
        p90: sorted[rank(90) - 1],
        p99: sorted[rank(99) - 1],
        max: sorted[sorted.len() - 1],
        source: values
            .iter()
            .map(|(_, source)| *source)
            .max()
            .unwrap_or(Source::Server),
    })
}

fn peak_parallel(conversations: &BTreeMap<(u32, u32), ConvAcc>) -> u32 {
    let mut events: Vec<(f64, i64, i64)> = Vec::new();
    for conv in conversations.values() {
        let start = conv.first_ms as f64;
        let end = conv.last_ms as f64 + conv.duration;
        let zero_length = end <= start;
        events.push((start, 1, 1));
        events.push((end, if zero_length { 2 } else { 0 }, -1));
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut open = 0i64;
    let mut peak = 0i64;
    for (_, _, delta) in events {
        open += delta;
        peak = peak.max(open);
    }
    peak as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize::{Api, Counts};
    use crate::table::{Composition, RowKind};

    fn measured_u32(value: u32, source: Source) -> Option<Measured<u32>> {
        Some(Measured { value, source })
    }

    fn measured_f64(value: f64, source: Source) -> Option<Measured<f64>> {
        Some(Measured { value, source })
    }

    fn row(id: u64, model: &str, t_start_ms: i64, session: u32, conversation: Option<u32>) -> Row {
        Row {
            id,
            api: Api::OpenAiChat,
            model: model.to_string(),
            client: "client".to_string(),
            t_start_ms,
            kind: RowKind::Turn,
            side_call_shape: None,
            session,
            conversation,
            turn: None,
            counts: Counts::default(),
            composition: Composition {
                system: Measured {
                    value: 0,
                    source: Source::Estimate,
                },
                tools: Measured {
                    value: 0,
                    source: Source::Estimate,
                },
                history: Measured {
                    value: 0,
                    source: Source::Estimate,
                },
                new_content: Measured {
                    value: 0,
                    source: Source::Estimate,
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

    #[test]
    fn empty_rows_give_no_window_and_no_models() {
        let summary = summarize(&[]);
        assert_eq!(summary.v, USAGE_SUMMARY_VERSION);
        assert!(summary.window.is_none());
        assert!(summary.models.is_empty());
    }

    #[test]
    fn window_spans_first_to_last_start() {
        let day = 86_400_000i64;
        let rows = vec![
            row(1, "m", 1000, 1, Some(1)),
            row(2, "m", 1000 + 2 * day, 1, Some(1)),
            row(3, "other", 1000 + day, 1, Some(1)),
        ];
        let summary = summarize(&rows);
        let window = summary.window.unwrap();
        assert_eq!((window.start_ms, window.end_ms), (1000, 1000 + 2 * day));
        assert!((window.days - 2.0).abs() < 1e-12);
        assert_eq!(summary.models.len(), 2);
        assert_eq!(summary.models[0].model, "m");
        assert_eq!(summary.models[0].requests, 2);
        assert_eq!(summary.models[1].model, "other");
        assert_eq!(summary.models[1].requests, 1);

        let single = summarize(&[row(1, "m", 5, 1, None)]);
        let window = single.window.unwrap();
        assert_eq!((window.start_ms, window.end_ms, window.days), (5, 5, 0.0));
    }

    #[test]
    fn ctx_tokens_nearest_rank_percentiles() {
        let rows: Vec<Row> = [7u32, 3, 10, 1, 5, 9, 2, 8, 4, 6]
            .iter()
            .enumerate()
            .map(|(i, &value)| {
                let mut r = row(i as u64 + 1, "m", i as i64, 1, Some(1));
                r.counts.prompt_tokens = measured_u32(value, Source::Server);
                r
            })
            .collect();
        let summary = summarize(&rows);
        assert_eq!(summary.models[0].requests, 10);
        assert_eq!(
            summary.models[0].ctx_tokens,
            Some(CtxPercentiles {
                p50: 5,
                p90: 9,
                p99: 10,
                max: 10,
                source: Source::Server,
            })
        );

        let rows: Vec<Row> = [40u32, 10, 30, 20]
            .iter()
            .enumerate()
            .map(|(i, &value)| {
                let mut r = row(i as u64 + 1, "m", i as i64, 1, Some(1));
                r.counts.prompt_tokens = measured_u32(value, Source::Server);
                r
            })
            .collect();
        assert_eq!(
            summarize(&rows).models[0].ctx_tokens,
            Some(CtxPercentiles {
                p50: 20,
                p90: 40,
                p99: 40,
                max: 40,
                source: Source::Server,
            })
        );
    }

    #[test]
    fn ctx_tokens_none_without_prompt_tokens() {
        let rows = vec![row(1, "m", 0, 1, Some(1)), row(2, "m", 1, 1, Some(1))];
        assert!(summarize(&rows).models[0].ctx_tokens.is_none());

        let mut with_prompt = row(3, "m", 2, 1, Some(1));
        with_prompt.counts.prompt_tokens = measured_u32(42, Source::Tokenizer);
        let summary = summarize(&[rows[0].clone(), rows[1].clone(), with_prompt]);
        assert_eq!(
            summary.models[0].ctx_tokens,
            Some(CtxPercentiles {
                p50: 42,
                p90: 42,
                p99: 42,
                max: 42,
                source: Source::Tokenizer,
            })
        );
    }

    #[test]
    fn ctx_tokens_and_totals_take_the_weakest_source() {
        let sources = [
            Source::Server,
            Source::Tokenizer,
            Source::Proxy,
            Source::Estimate,
        ];
        let rows: Vec<Row> = sources
            .iter()
            .enumerate()
            .map(|(i, &source)| {
                let mut r = row(i as u64 + 1, "m", i as i64, 1, Some(1));
                r.counts.prompt_tokens = measured_u32(100, source);
                r.counts.prefill_ms = measured_f64(100.0, source);
                r
            })
            .collect();
        let model = &summarize(&rows).models[0];
        assert_eq!(model.ctx_tokens.unwrap().source, Source::Estimate);
        assert_eq!(
            model.prefill_ms,
            Some(Measured {
                value: 400.0,
                source: Source::Estimate
            })
        );
        assert!(model.decode_ms.is_none());
    }

    #[test]
    fn prefill_share_needs_both_sides_and_a_positive_denominator() {
        let mut both = row(1, "m", 0, 1, Some(1));
        both.counts.prefill_ms = measured_f64(100.0, Source::Server);
        both.counts.decode_ms = measured_f64(300.0, Source::Server);
        let share = summarize(&[both]).models[0].prefill_share.unwrap();
        assert!((share - 0.25).abs() < 1e-12);

        let mut prefill_only = row(1, "m", 0, 1, Some(1));
        prefill_only.counts.prefill_ms = measured_f64(100.0, Source::Server);
        assert!(summarize(&[prefill_only]).models[0].prefill_share.is_none());

        let mut zero = row(1, "m", 0, 1, Some(1));
        zero.counts.prefill_ms = measured_f64(0.0, Source::Server);
        zero.counts.decode_ms = measured_f64(0.0, Source::Server);
        assert!(summarize(&[zero]).models[0].prefill_share.is_none());
    }

    #[test]
    fn peak_parallel_conversations_counts_overlaps() {
        let mut a_last = row(2, "m", 1000, 1, Some(1));
        a_last.counts.prefill_ms = measured_f64(500.0, Source::Server);
        a_last.counts.decode_ms = measured_f64(500.0, Source::Server);
        let b_last = row(4, "m", 1500, 1, Some(2));
        let mut c_only = row(5, "m", 5000, 2, Some(3));
        c_only.counts.prefill_ms = measured_f64(100.0, Source::Server);
        c_only.counts.decode_ms = measured_f64(100.0, Source::Server);
        let mut other = row(7, "other", 100, 1, Some(1));
        other.counts.prefill_ms = measured_f64(10.0, Source::Server);
        other.counts.decode_ms = measured_f64(10.0, Source::Server);
        let rows = vec![
            row(1, "m", 0, 1, Some(1)),
            a_last,
            row(3, "m", 500, 1, Some(2)),
            b_last,
            c_only,
            row(6, "m", 100, 1, None),
            other,
        ];
        let summary = summarize(&rows);
        assert_eq!(summary.models[0].model, "m");
        assert_eq!(summary.models[0].peak_parallel_conversations, 2);
        assert_eq!(summary.models[1].model, "other");
        assert_eq!(summary.models[1].peak_parallel_conversations, 1);
    }

    #[test]
    fn peak_parallel_ends_before_starts_at_equal_times() {
        let a_last = row(2, "m", 1000, 1, Some(1));
        let mut b_last = row(4, "m", 2000, 1, Some(2));
        b_last.counts.prefill_ms = measured_f64(100.0, Source::Server);
        b_last.counts.decode_ms = measured_f64(100.0, Source::Server);
        let rows = vec![
            row(1, "m", 0, 1, Some(1)),
            a_last,
            row(3, "m", 1000, 1, Some(2)),
            b_last,
        ];
        assert_eq!(summarize(&rows).models[0].peak_parallel_conversations, 1);
    }

    #[test]
    fn peak_parallel_counts_zero_length_intervals_at_their_instant() {
        let rows = vec![
            row(1, "m", 1000, 1, Some(1)),
            row(2, "m", 1000, 1, Some(2)),
            row(3, "m", 5000, 1, Some(3)),
        ];
        assert_eq!(summarize(&rows).models[0].peak_parallel_conversations, 2);
        let single = summarize(&[row(1, "m", 1000, 1, Some(1))]);
        assert_eq!(single.models[0].peak_parallel_conversations, 1);
    }
}

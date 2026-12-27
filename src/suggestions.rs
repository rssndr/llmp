use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::Config;
use crate::findings::{Confidence, Finding, FindingKind};
use crate::measured::{Measured, Source};
use crate::normalize::Exchange;
use crate::table::{BreakCause, Cause, Loss, Row, RowKind, Table};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    pub model: Option<String>,
    pub client: Option<String>,
    pub rows: Vec<u64>,
    pub savings_tokens: Option<Measured<u32>>,
    pub savings_ms: Option<SavingsRange>,
    pub confidence: Confidence,
    pub additive: bool,
    pub evidence: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SavingsRange {
    pub low: Measured<f64>,
    pub high: Measured<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionKind {
    StabilizePromptTail,
    StabilizeSystemPrompt,
    VolatilePromptContent,
    RemoveUnusedTool,
    ShrinkToolSchema,
    ShrinkSystemPrompt,
    MoveSideCallsOffModel,
}

const BULK_MIN_EVALUATED: u32 = 50;

const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

const MONTHS: [&str; 11] = [
    "january",
    "february",
    "march",
    "april",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

struct Rates<'a> {
    model: BTreeMap<&'a str, f64>,
    client: BTreeMap<&'a str, f64>,
}

struct Walk {
    break_index: Option<usize>,
    system_changed: bool,
    tail_only: bool,
}

pub(crate) fn suggest(
    exchanges: &[Exchange],
    table: &Table,
    findings: &[Finding],
    config: &Config,
) -> Vec<Suggestion> {
    let exchanges_by_id: BTreeMap<u64, &Exchange> = exchanges.iter().map(|x| (x.id, x)).collect();
    let rows_by_id: BTreeMap<u64, &Row> = table.rows.iter().map(|r| (r.id, r)).collect();
    let rates = rates_for(table);
    let mut out = Vec::new();
    out.extend(stabilize_prompt_tail(
        table,
        &exchanges_by_id,
        &rates,
        config,
    ));
    out.extend(stabilize_system_prompt(
        &exchanges_by_id,
        &rows_by_id,
        &rates,
        findings,
    ));
    out.extend(volatile_prompt_content(
        table,
        &exchanges_by_id,
        &rates,
        config,
    ));
    out.extend(remove_unused_tool(table, &rates, findings));
    out.extend(shrink_tool_schema(table, &rates, findings));
    out.extend(shrink_system_prompt(&rows_by_id, &rates, findings));
    out.extend(move_side_calls_off_model(table, &rates, findings));
    out.sort_by(order);
    out
}

fn rates_for(table: &Table) -> Rates<'_> {
    rates_for_rows(&table.rows)
}

fn rates_for_rows(rows: &[Row]) -> Rates<'_> {
    let mut by_model: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    let mut by_client: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    for row in rows {
        by_model.entry(row.model.as_str()).or_default().push(row);
        by_client.entry(row.client.as_str()).or_default().push(row);
    }
    Rates {
        model: by_model
            .iter()
            .filter_map(|(model, rows)| bulk_rate(rows.iter().copied()).map(|rate| (*model, rate)))
            .collect(),
        client: by_client
            .iter()
            .filter_map(|(client, rows)| {
                bulk_rate(rows.iter().copied()).map(|rate| (*client, rate))
            })
            .collect(),
    }
}

fn bulk_rate<'a>(rows: impl Iterator<Item = &'a Row>) -> Option<f64> {
    let mut ms = 0.0f64;
    let mut evaluated = 0.0f64;
    for row in rows {
        if let (Some(prefill), Some(eval)) = (row.counts.prefill_ms, row.counts.evaluated_tokens)
            && prefill.source == Source::Server
            && eval.value >= BULK_MIN_EVALUATED
        {
            ms += prefill.value;
            evaluated += f64::from(eval.value);
        }
    }
    (evaluated > 0.0).then_some(ms / evaluated)
}

fn own_rate(row: &Row) -> Option<f64> {
    let prefill = row.counts.prefill_ms?;
    let evaluated = row.counts.evaluated_tokens?;
    (evaluated.value > 0).then(|| prefill.value / f64::from(evaluated.value))
}

struct Priced {
    own: Option<f64>,
    tokens: f64,
    prefill: Option<f64>,
    bulk: Option<f64>,
}

fn price_range(pairs: &[Priced]) -> Option<SavingsRange> {
    if pairs.is_empty() {
        return None;
    }
    let mut low = 0.0f64;
    let mut high = 0.0f64;
    let mut priced = false;
    for pair in pairs {
        let Some(bulk) = pair.bulk else { continue };
        priced = true;
        let low_rate = pair.own.map_or(bulk, |own| own.min(bulk));
        let cap = |value: f64| pair.prefill.map_or(value, |prefill| value.min(prefill));
        low += cap(pair.tokens * low_rate);
        high += cap(pair.tokens * bulk);
    }
    priced.then_some(SavingsRange {
        low: Measured {
            value: low,
            source: Source::Estimate,
        },
        high: Measured {
            value: high,
            source: Source::Estimate,
        },
    })
}

fn evaluated_head(row: &Row) -> f64 {
    let Some(reused) = row.counts.reused_tokens else {
        return 0.0;
    };
    let head = f64::from(row.composition.system.value + row.composition.tools.value);
    let evaluated = (head - f64::from(reused.value)).clamp(0.0, head);
    match row.counts.evaluated_tokens {
        Some(count) => evaluated.min(f64::from(count.value)),
        None => evaluated,
    }
}

fn evaluated_system(row: &Row) -> f64 {
    let Some(reused) = row.counts.reused_tokens else {
        return 0.0;
    };
    let system = f64::from(row.composition.system.value);
    (system - f64::from(reused.value)).clamp(0.0, system)
}

fn loss_savings<'a>(
    rows: &[&'a Row],
    get: impl Fn(&'a Row) -> Option<&'a Loss>,
    bulk: Option<f64>,
) -> (Option<Measured<u32>>, Option<SavingsRange>) {
    let mut tokens = 0u64;
    let mut source: Option<Source> = None;
    let mut pairs: Vec<Priced> = Vec::new();
    for &row in rows {
        let Some(loss) = get(row) else { continue };
        tokens += u64::from(loss.tokens);
        if let Some(prefill) = row.counts.prefill_ms {
            source = Some(match source {
                Some(current) => current.max(prefill.source),
                None => prefill.source,
            });
        }
        pairs.push(Priced {
            own: own_rate(row),
            tokens: f64::from(loss.tokens),
            prefill: row.counts.prefill_ms.map(|m| m.value),
            bulk,
        });
    }
    let savings_tokens = (!pairs.is_empty()).then(|| Measured {
        value: u32::try_from(tokens).unwrap_or(u32::MAX),
        source: source.unwrap_or(Source::Estimate),
    });
    let savings_ms = price_range(&pairs);
    (savings_tokens, savings_ms)
}

fn counter_confidence(measured: usize, high_rows: u32) -> Confidence {
    match measured {
        0 => Confidence::Low,
        n if (n as u32) < high_rows => Confidence::Medium,
        _ => Confidence::High,
    }
}

fn prefix_walk(prev: &Exchange, cur: &Exchange) -> Walk {
    if prev.tools_hash != cur.tools_hash {
        return Walk {
            break_index: None,
            system_changed: false,
            tail_only: false,
        };
    }
    let overlap = prev.messages.len().min(cur.messages.len());
    let k = (0..overlap)
        .take_while(|&i| prev.messages[i].hash == cur.messages[i].hash)
        .count();
    if k == overlap {
        return Walk {
            break_index: None,
            system_changed: false,
            tail_only: false,
        };
    }
    let (prev_msg, cur_msg) = (&prev.messages[k], &cur.messages[k]);
    let system_changed = cur_msg.role == "system";
    Walk {
        break_index: Some(k),
        system_changed,
        tail_only: system_changed && prev_msg.head == cur_msg.head && prev_msg.tail != cur_msg.tail,
    }
}

fn tail_only_break(row: &Row, exchanges: &BTreeMap<u64, &Exchange>) -> bool {
    let Some(prev) = row.linked_to.and_then(|id| exchanges.get(&id).copied()) else {
        return false;
    };
    let Some(cur) = exchanges.get(&row.id).copied() else {
        return false;
    };
    prefix_walk(prev, cur).tail_only
}

fn stabilize_prompt_tail(
    table: &Table,
    exchanges: &BTreeMap<u64, &Exchange>,
    rates: &Rates,
    config: &Config,
) -> Vec<Suggestion> {
    let thresholds = &config.thresholds;
    let mut groups: BTreeMap<(&str, &str), Vec<&Row>> = BTreeMap::new();
    for row in &table.rows {
        groups
            .entry((row.model.as_str(), row.client.as_str()))
            .or_default()
            .push(row);
    }
    let mut out = Vec::new();
    for ((model, client), rows) in groups {
        let mut session_sizes: BTreeMap<u32, usize> = BTreeMap::new();
        for row in &rows {
            *session_sizes.entry(row.session).or_default() += 1;
        }
        let min_session = thresholds.prefix_break_min_session_rows as usize;
        let links: Vec<&Row> = rows
            .iter()
            .copied()
            .filter(|r| {
                r.kind == RowKind::Turn
                    && r.linked_to.is_some()
                    && !r.new_conversation
                    && session_sizes
                        .get(&r.session)
                        .is_some_and(|&n| n >= min_session)
            })
            .collect();
        let breaks: Vec<&Row> = links
            .iter()
            .copied()
            .filter(|r| tail_only_break(r, exchanges))
            .collect();
        if breaks.len() < 2 {
            continue;
        }
        let broken = breaks.len() as u64;
        let link_count = links.len() as u64;
        if broken * 10_000 < link_count * u64::from(thresholds.prefix_break_share_bp) {
            continue;
        }
        let (savings_tokens, savings_ms) = loss_savings(
            &breaks,
            |r| r.lost_client.as_ref(),
            rates.model.get(model).copied(),
        );
        let measured = breaks.iter().filter(|r| r.loss_measured).count();
        out.push(Suggestion {
            kind: SuggestionKind::StabilizePromptTail,
            model: Some(model.to_string()),
            client: Some(client.to_string()),
            rows: breaks.iter().map(|r| r.id).collect(),
            savings_tokens,
            savings_ms,
            confidence: counter_confidence(measured, thresholds.high_rows),
            additive: false,
            evidence: json!({
                "role": "system",
                "breaks": breaks.len(),
                "links": links.len(),
            }),
        });
    }
    out
}

fn stabilize_system_prompt(
    exchanges: &BTreeMap<u64, &Exchange>,
    rows_by_id: &BTreeMap<u64, &Row>,
    rates: &Rates,
    findings: &[Finding],
) -> Vec<Suggestion> {
    let mut out = Vec::new();
    for finding in findings {
        if finding.kind != FindingKind::PrefixBreak {
            continue;
        }
        if finding.evidence.get("break_cause").and_then(Value::as_str) != Some("system_changed") {
            continue;
        }
        let remaining: Vec<&Row> = finding
            .rows
            .iter()
            .filter_map(|id| rows_by_id.get(id).copied())
            .filter(|r| !tail_only_break(r, exchanges))
            .collect();
        if remaining.is_empty() {
            continue;
        }
        let bulk = finding
            .model
            .as_deref()
            .and_then(|model| rates.model.get(model).copied());
        let (savings_tokens, savings_ms) =
            loss_savings(&remaining, |r| r.lost_client.as_ref(), bulk);
        let mut evidence = Map::new();
        for key in ["break_cause", "broken", "links"] {
            if let Some(value) = finding.evidence.get(key) {
                evidence.insert(key.to_string(), value.clone());
            }
        }
        out.push(Suggestion {
            kind: SuggestionKind::StabilizeSystemPrompt,
            model: finding.model.clone(),
            client: finding.client.clone(),
            rows: remaining.iter().map(|r| r.id).collect(),
            savings_tokens,
            savings_ms,
            confidence: finding.confidence,
            additive: false,
            evidence: Value::Object(evidence),
        });
    }
    out
}

fn volatile_prompt_content(
    table: &Table,
    exchanges: &BTreeMap<u64, &Exchange>,
    rates: &Rates,
    config: &Config,
) -> Vec<Suggestion> {
    let mut groups: BTreeMap<(&str, &str), Vec<&Row>> = BTreeMap::new();
    for row in &table.rows {
        if row.break_cause == Some(BreakCause::SystemChanged) {
            groups
                .entry((row.model.as_str(), row.client.as_str()))
                .or_default()
                .push(row);
        }
    }
    let mut out = Vec::new();
    for ((model, client), rows) in groups {
        let mut matching: Vec<(&Row, &'static str)> = Vec::new();
        for row in rows {
            if let Some(pattern) = volatile_pattern(row, exchanges) {
                matching.push((row, pattern));
            }
        }
        if matching.len() < 2 {
            continue;
        }
        let breaks: Vec<&Row> = matching.iter().map(|(row, _)| *row).collect();
        let (savings_tokens, savings_ms) = loss_savings(
            &breaks,
            |r| r.lost_client.as_ref(),
            rates.model.get(model).copied(),
        );
        let measured = breaks.iter().filter(|r| r.loss_measured).count();
        out.push(Suggestion {
            kind: SuggestionKind::VolatilePromptContent,
            model: Some(model.to_string()),
            client: Some(client.to_string()),
            rows: breaks.iter().map(|r| r.id).collect(),
            savings_tokens,
            savings_ms,
            confidence: counter_confidence(measured, config.thresholds.high_rows),
            additive: false,
            evidence: json!({
                "pattern": matching[0].1,
                "breaks": matching.len(),
            }),
        });
    }
    out
}

fn volatile_pattern(row: &Row, exchanges: &BTreeMap<u64, &Exchange>) -> Option<&'static str> {
    let prev = row.linked_to.and_then(|id| exchanges.get(&id).copied())?;
    let cur = exchanges.get(&row.id).copied()?;
    let walk = prefix_walk(prev, cur);
    if !walk.system_changed {
        return None;
    }
    let index = walk.break_index?;
    let message = cur.messages.get(index)?;
    let text = message.text.as_deref()?;
    let region = match prev.messages.get(index).and_then(|m| m.text.as_deref()) {
        Some(prev_text) => changed_region(prev_text, text),
        None => (0, text.len()),
    };
    pattern_name(text, region)
}

fn changed_region(prev: &str, cur: &str) -> (usize, usize) {
    let p: Vec<char> = prev.chars().collect();
    let c: Vec<char> = cur.chars().collect();
    let shortest = p.len().min(c.len());
    let head = p.iter().zip(c.iter()).take_while(|(a, b)| a == b).count();
    let tail = p
        .iter()
        .rev()
        .zip(c.iter().rev())
        .take(shortest - head)
        .take_while(|(a, b)| a == b)
        .count();
    let start: usize = c.iter().take(head).map(|ch| ch.len_utf8()).sum();
    let end: usize = c.iter().take(c.len() - tail).map(|ch| ch.len_utf8()).sum();
    (start, end)
}

fn overlaps(region: (usize, usize), start: usize, end: usize) -> bool {
    start < region.1 && region.0 < end
}

fn pattern_name(text: &str, region: (usize, usize)) -> Option<&'static str> {
    let bytes = text.as_bytes();
    if iso_date_in(bytes, region) {
        return Some("iso_date");
    }
    if time_in(bytes, region) {
        return Some("time");
    }
    if WEEKDAYS.iter().any(|day| word_in(text, day, region)) {
        return Some("weekday");
    }
    if MONTHS.iter().any(|month| word_in(text, month, region)) {
        return Some("month");
    }
    if word_in(text, "today", region) {
        return Some("today");
    }
    if word_in(text, "tomorrow", region) {
        return Some("tomorrow");
    }
    if word_in(text, "yesterday", region) {
        return Some("yesterday");
    }
    None
}

fn iso_date_in(bytes: &[u8], region: (usize, usize)) -> bool {
    if bytes.len() < 10 {
        return false;
    }
    for i in 0..=bytes.len() - 10 {
        if i > 0 && bytes[i - 1].is_ascii_digit() {
            continue;
        }
        let d = &bytes[i..i + 10];
        if d[..4].iter().all(u8::is_ascii_digit)
            && d[4] == b'-'
            && d[5..7].iter().all(u8::is_ascii_digit)
            && d[7] == b'-'
            && d[8..].iter().all(u8::is_ascii_digit)
            && (i + 10 == bytes.len() || !bytes[i + 10].is_ascii_digit())
            && overlaps(region, i, i + 10)
        {
            return true;
        }
    }
    false
}

fn time_in(bytes: &[u8], region: (usize, usize)) -> bool {
    if bytes.len() < 5 {
        return false;
    }
    for i in 0..=bytes.len() - 5 {
        if i > 0 && bytes[i - 1].is_ascii_digit() {
            continue;
        }
        if !bytes[i..i + 2].iter().all(u8::is_ascii_digit) || bytes[i + 2] != b':' {
            continue;
        }
        if !bytes[i + 3..i + 5].iter().all(u8::is_ascii_digit) {
            continue;
        }
        let end = i + 5;
        let match_end = if end + 3 <= bytes.len()
            && bytes[end] == b':'
            && bytes[end + 1..end + 3].iter().all(u8::is_ascii_digit)
            && (end + 3 == bytes.len() || !bytes[end + 3].is_ascii_digit())
        {
            end + 3
        } else if end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b':') {
            continue;
        } else {
            end
        };
        if overlaps(region, i, match_end) {
            return true;
        }
    }
    false
}

fn word_in(text: &str, word: &str, region: (usize, usize)) -> bool {
    let hay = text.as_bytes();
    let needle = word.as_bytes();
    if needle.is_empty() || hay.len() < needle.len() {
        return false;
    }
    for i in 0..=hay.len() - needle.len() {
        if i > 0 && hay[i - 1].is_ascii_alphabetic() {
            continue;
        }
        if !hay[i..i + needle.len()].eq_ignore_ascii_case(needle) {
            continue;
        }
        let end = i + needle.len();
        if end < hay.len() && hay[end].is_ascii_alphabetic() {
            continue;
        }
        if overlaps(region, i, end) {
            return true;
        }
    }
    false
}

fn client_tools_source(table: &Table, client: &str) -> Source {
    table
        .rows
        .iter()
        .filter(|r| r.client == client)
        .map(|r| r.composition.tools.source)
        .max()
        .unwrap_or(Source::Estimate)
}

fn tool_priced_rows(
    table: &Table,
    client: &str,
    per_row_tokens: f64,
    offered: u64,
) -> (Vec<Priced>, Vec<u64>) {
    let rows: Vec<&Row> = table
        .rows
        .iter()
        .filter(|r| r.client == client && r.kind != RowKind::SideCall)
        .collect();
    let share = offered as f64 / rows.len().max(1) as f64;
    let mut pairs = Vec::new();
    let mut contributing = Vec::new();
    for row in rows {
        let evaluated = evaluated_head(row).min(per_row_tokens);
        if evaluated <= 0.0 {
            continue;
        }
        contributing.push(row.id);
        pairs.push(Priced {
            own: own_rate(row),
            tokens: evaluated * share,
            prefill: row.counts.prefill_ms.map(|m| m.value),
            bulk: None,
        });
    }
    (pairs, contributing)
}

fn remove_unused_tool(table: &Table, rates: &Rates, findings: &[Finding]) -> Vec<Suggestion> {
    let mut out = Vec::new();
    for finding in findings {
        if finding.kind != FindingKind::UnusedTool {
            continue;
        }
        let Some(client) = finding.client.as_deref() else {
            continue;
        };
        let Some(tool) = finding.evidence.get("tool").and_then(Value::as_str) else {
            continue;
        };
        let Some(offered) = finding.evidence.get("offered").and_then(Value::as_u64) else {
            continue;
        };
        let schema_tokens = finding
            .evidence
            .get("schema_tokens")
            .and_then(Value::as_u64)
            .or(finding.context_tokens.map(u64::from))
            .or_else(|| {
                table
                    .tools
                    .iter()
                    .find(|t| t.client == client && t.name == tool)
                    .map(|t| u64::from(t.schema_tokens))
            });
        let Some(schema_tokens) = schema_tokens else {
            continue;
        };
        let tokens = u32::try_from(schema_tokens.saturating_mul(offered)).unwrap_or(u32::MAX);
        let (mut priced, contributing) =
            tool_priced_rows(table, client, schema_tokens as f64, offered);
        let bulk = rates.client.get(client).copied();
        for pair in &mut priced {
            pair.bulk = bulk;
        }
        out.push(Suggestion {
            kind: SuggestionKind::RemoveUnusedTool,
            model: None,
            client: Some(client.to_string()),
            rows: contributing,
            savings_tokens: Some(Measured {
                value: tokens,
                source: client_tools_source(table, client),
            }),
            savings_ms: price_range(&priced),
            confidence: finding.confidence,
            additive: false,
            evidence: json!({
                "tool": tool,
                "offered": offered,
                "schema_tokens": schema_tokens,
            }),
        });
    }
    out
}

fn shrink_tool_schema(table: &Table, rates: &Rates, findings: &[Finding]) -> Vec<Suggestion> {
    let mut out = Vec::new();
    for finding in findings {
        if finding.kind != FindingKind::LargeToolSchema {
            continue;
        }
        let Some(client) = finding.client.as_deref() else {
            continue;
        };
        let Some(tool) = finding.evidence.get("tool").and_then(Value::as_str) else {
            continue;
        };
        let Some(schema_tokens) = finding
            .evidence
            .get("schema_tokens")
            .and_then(Value::as_u64)
        else {
            continue;
        };
        let Some(threshold) = finding.evidence.get("threshold").and_then(Value::as_u64) else {
            continue;
        };
        if schema_tokens <= threshold {
            continue;
        }
        let Some(usage) = table
            .tools
            .iter()
            .find(|t| t.client == client && t.name == tool)
        else {
            continue;
        };
        let offered = u64::from(usage.offered);
        let tokens = u32::try_from((schema_tokens - threshold) * offered).unwrap_or(u32::MAX);
        let (mut priced, contributing) =
            tool_priced_rows(table, client, (schema_tokens - threshold) as f64, offered);
        let bulk = rates.client.get(client).copied();
        for pair in &mut priced {
            pair.bulk = bulk;
        }
        out.push(Suggestion {
            kind: SuggestionKind::ShrinkToolSchema,
            model: None,
            client: Some(client.to_string()),
            rows: contributing,
            savings_tokens: Some(Measured {
                value: tokens,
                source: client_tools_source(table, client),
            }),
            savings_ms: price_range(&priced),
            confidence: finding.confidence,
            additive: false,
            evidence: json!({
                "tool": tool,
                "schema_tokens": schema_tokens,
                "threshold": threshold,
                "offered": offered,
            }),
        });
    }
    out
}

fn shrink_system_prompt(
    rows_by_id: &BTreeMap<u64, &Row>,
    rates: &Rates,
    findings: &[Finding],
) -> Vec<Suggestion> {
    let mut out = Vec::new();
    for finding in findings {
        if finding.kind != FindingKind::LargeSystemPrompt {
            continue;
        }
        let Some(threshold) = finding.evidence.get("threshold").and_then(Value::as_u64) else {
            continue;
        };
        let counting: Vec<&Row> = finding
            .rows
            .iter()
            .filter_map(|id| rows_by_id.get(id).copied())
            .filter(|r| u64::from(r.composition.system.value) > threshold)
            .collect();
        if counting.is_empty() {
            continue;
        }
        let mut tokens = 0u64;
        let mut pairs: Vec<Priced> = Vec::new();
        let mut contributing = Vec::new();
        for row in &counting {
            let saving = u64::from(row.composition.system.value) - threshold;
            tokens += saving;
            let evaluated = evaluated_system(row).min(saving as f64);
            if evaluated <= 0.0 {
                continue;
            }
            contributing.push(row.id);
            pairs.push(Priced {
                own: own_rate(row),
                tokens: evaluated,
                prefill: row.counts.prefill_ms.map(|m| m.value),
                bulk: None,
            });
        }
        let source = counting
            .iter()
            .map(|r| r.composition.system.source)
            .max()
            .unwrap_or(Source::Estimate);
        let bulk = finding
            .model
            .as_deref()
            .and_then(|model| rates.model.get(model).copied());
        for pair in &mut pairs {
            pair.bulk = bulk;
        }
        out.push(Suggestion {
            kind: SuggestionKind::ShrinkSystemPrompt,
            model: finding.model.clone(),
            client: finding.client.clone(),
            rows: contributing,
            savings_tokens: Some(Measured {
                value: u32::try_from(tokens).unwrap_or(u32::MAX),
                source,
            }),
            savings_ms: price_range(&pairs),
            confidence: finding.confidence,
            additive: false,
            evidence: json!({
                "system_tokens": finding.evidence.get("system_tokens").cloned().unwrap_or(Value::Null),
                "threshold": threshold,
                "rows": counting.len(),
            }),
        });
    }
    out
}

fn move_side_calls_off_model(
    table: &Table,
    rates: &Rates,
    findings: &[Finding],
) -> Vec<Suggestion> {
    let mut out = Vec::new();
    for finding in findings {
        if finding.kind != FindingKind::SideCallOnConversationModel {
            continue;
        }
        let Some(model) = finding.model.as_deref() else {
            continue;
        };
        let contributing: Vec<&Row> = table
            .rows
            .iter()
            .filter(|r| {
                r.model == model && r.cause == Some(Cause::SideCall) && r.lost_external.is_some()
            })
            .collect();
        let (savings_tokens, savings_ms) = loss_savings(
            &contributing,
            |r| r.lost_external.as_ref(),
            rates.model.get(model).copied(),
        );
        let mut evidence = Map::new();
        for key in ["side_calls", "turns_after_side_calls", "shapes"] {
            if let Some(value) = finding.evidence.get(key) {
                evidence.insert(key.to_string(), value.clone());
            }
        }
        out.push(Suggestion {
            kind: SuggestionKind::MoveSideCallsOffModel,
            model: finding.model.clone(),
            client: finding.client.clone(),
            rows: contributing.iter().map(|r| r.id).collect(),
            savings_tokens,
            savings_ms,
            confidence: finding.confidence,
            additive: false,
            evidence: Value::Object(evidence),
        });
    }
    out
}

pub fn combined_loss_bound(rows: &[Row], suggestions: &[Suggestion]) -> Option<SavingsRange> {
    let client_kinds = [
        SuggestionKind::StabilizePromptTail,
        SuggestionKind::StabilizeSystemPrompt,
        SuggestionKind::VolatilePromptContent,
    ];
    let client_ids: BTreeSet<u64> = suggestions
        .iter()
        .filter(|s| client_kinds.contains(&s.kind))
        .flat_map(|s| s.rows.iter().copied())
        .collect();
    let side_call_ids: BTreeSet<u64> = suggestions
        .iter()
        .filter(|s| s.kind == SuggestionKind::MoveSideCallsOffModel)
        .flat_map(|s| s.rows.iter().copied())
        .collect();
    let ids: BTreeSet<u64> = client_ids.union(&side_call_ids).copied().collect();
    if ids.is_empty() {
        return None;
    }
    let rates = rates_for_rows(rows);
    let by_id: BTreeMap<u64, &Row> = rows.iter().map(|r| (r.id, r)).collect();
    let mut pairs = Vec::new();
    for id in ids {
        let Some(row) = by_id.get(&id) else { continue };
        if !row.loss_measured {
            continue;
        }
        let mut tokens = 0u32;
        if client_ids.contains(&id) {
            tokens += row.lost_client.as_ref().map_or(0, |l| l.tokens);
        }
        if side_call_ids.contains(&id)
            && let Some(loss) = &row.lost_external
            && loss.cause == "side_call"
        {
            tokens += loss.tokens;
        }
        if tokens == 0 {
            continue;
        }
        pairs.push(Priced {
            own: own_rate(row),
            tokens: f64::from(tokens),
            prefill: row.counts.prefill_ms.map(|m| m.value),
            bulk: rates.model.get(row.model.as_str()).copied(),
        });
    }
    price_range(&pairs)
}

fn order(a: &Suggestion, b: &Suggestion) -> Ordering {
    let high = |s: &Suggestion| s.savings_ms.map(|range| range.high.value);
    match (high(a), high(b)) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => y.total_cmp(&x),
    }
    .then_with(|| (a.kind as u8).cmp(&(b.kind as u8)))
    .then_with(|| a.model.cmp(&b.model))
    .then_with(|| a.client.cmp(&b.client))
    .then_with(|| a.evidence.to_string().cmp(&b.evidence.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normalize::{Api, Counts, Msg};
    use crate::record::{Output, Params};
    use crate::table::{Composition, ToolUsage};

    fn msg(role: &str, hash: &str, head: &str, tail: &str, text: Option<&str>) -> Msg {
        Msg {
            role: role.into(),
            hash: hash.into(),
            chars: 100,
            tokens: None,
            head: head.into(),
            tail: tail.into(),
            text: text.map(str::to_string),
            tool_calls: Vec::new(),
            tool_call_id: None,
            name: None,
        }
    }

    fn sys(hash: &str, head: &str, tail: &str, text: Option<&str>) -> Msg {
        msg("system", hash, head, tail, text)
    }

    fn exchange(id: u64, messages: Vec<Msg>) -> Exchange {
        Exchange {
            id,
            t_start_ms: id as i64 * 100,
            t_end_ms: id as i64 * 100 + 50,
            api: Api::OpenAiChat,
            model: "m".into(),
            user_agent: Some("agent".into()),
            messages,
            tools: Vec::new(),
            tools_hash: None,
            params: Params::default(),
            counts: Counts::default(),
            output: Output::default(),
            ok: true,
        }
    }

    fn row(id: u64) -> Row {
        Row {
            id,
            api: Api::OpenAiChat,
            model: "m".into(),
            client: "c".into(),
            t_start_ms: id as i64 * 100,
            kind: RowKind::Turn,
            side_call_shape: None,
            session: 1,
            conversation: Some(1),
            turn: Some(1),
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

    fn served_row(mut row: Row, evaluated: u32, prefill_ms: f64) -> Row {
        row.counts.evaluated_tokens = Some(Measured {
            value: evaluated,
            source: Source::Server,
        });
        row.counts.prefill_ms = Some(Measured {
            value: prefill_ms,
            source: Source::Server,
        });
        row
    }

    fn reused(mut row: Row, tokens: u32) -> Row {
        row.counts.reused_tokens = Some(Measured {
            value: tokens,
            source: Source::Server,
        });
        row
    }

    fn loss(cause: &str, tokens: u32) -> Loss {
        Loss {
            cause: cause.into(),
            tokens,
            ms: None,
        }
    }

    fn table(rows: Vec<Row>, tools: Vec<ToolUsage>) -> Table {
        Table {
            rows,
            tools,
            clients: Vec::new(),
        }
    }

    fn finding(kind: FindingKind) -> Finding {
        Finding {
            kind,
            model: None,
            client: None,
            rows: Vec::new(),
            lost_tokens: None,
            lost_ms: None,
            context_tokens: None,
            confidence: Confidence::Medium,
            evidence: Value::Null,
        }
    }

    fn tail_fixture() -> (Vec<Exchange>, Table) {
        let user = |hash: &str| msg("user", hash, "h", "t", None);
        let assistant = |hash: &str| msg("assistant", hash, "h", "t", None);
        let exchanges = vec![
            exchange(1, vec![sys("s1", "head", "t1", None), user("u1")]),
            exchange(
                2,
                vec![
                    sys("s2", "head", "t2", None),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                ],
            ),
            exchange(
                3,
                vec![
                    sys("s3", "head", "t3", None),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                    assistant("a2"),
                    user("u3"),
                ],
            ),
            exchange(
                4,
                vec![
                    sys("s3", "head", "t3", None),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                    assistant("a2"),
                    user("u3"),
                    assistant("a3"),
                    user("u4"),
                ],
            ),
        ];
        let mut rows: Vec<Row> = (1..=4).map(|id| served_row(row(id), 100, 1000.0)).collect();
        rows[1].linked_to = Some(1);
        rows[1].break_cause = Some(BreakCause::SystemChanged);
        rows[1].lost_client = Some(loss("system_changed", 500));
        rows[1].loss_measured = true;
        rows[2].linked_to = Some(2);
        rows[2].break_cause = Some(BreakCause::SystemChanged);
        rows[2].lost_client = Some(loss("system_changed", 500));
        rows[2].loss_measured = true;
        rows[3].linked_to = Some(3);
        (exchanges, table(rows, Vec::new()))
    }

    #[test]
    fn stabilize_prompt_tail_fires_on_tail_only_breaks() {
        let (exchanges, table) = tail_fixture();
        let suggestions = suggest(&exchanges, &table, &[], &Config::default());
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert_eq!(s.kind, SuggestionKind::StabilizePromptTail);
        assert_eq!(s.model.as_deref(), Some("m"));
        assert_eq!(s.client.as_deref(), Some("c"));
        assert_eq!(s.rows, vec![2, 3]);
        assert_eq!(
            s.savings_tokens,
            Some(Measured {
                value: 1000,
                source: Source::Server
            })
        );
        let range = s.savings_ms.unwrap();
        assert_eq!((range.low.value, range.high.value), (2000.0, 2000.0));
        assert_eq!(range.low.source, Source::Estimate);
        assert_eq!(range.high.source, Source::Estimate);
        assert_eq!(s.confidence, Confidence::Medium);
        assert!(!s.additive);
        assert_eq!(
            s.evidence,
            json!({"role": "system", "breaks": 2, "links": 3})
        );
    }

    #[test]
    fn stabilize_prompt_tail_needs_two_breaks() {
        let user = |hash: &str| msg("user", hash, "h", "t", None);
        let assistant = |hash: &str| msg("assistant", hash, "h", "t", None);
        let exchanges = vec![
            exchange(1, vec![sys("s1", "head", "t1", None), user("u1")]),
            exchange(
                2,
                vec![
                    sys("s2", "head", "t2", None),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                ],
            ),
            exchange(
                3,
                vec![
                    sys("s3", "OTHER", "t3", None),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                    assistant("a2"),
                    user("u3"),
                ],
            ),
        ];
        let mut rows: Vec<Row> = (1..=3).map(|id| served_row(row(id), 100, 1000.0)).collect();
        rows[1].linked_to = Some(1);
        rows[1].break_cause = Some(BreakCause::SystemChanged);
        rows[2].linked_to = Some(2);
        rows[2].break_cause = Some(BreakCause::SystemChanged);
        let suggestions = suggest(
            &exchanges,
            &table(rows, Vec::new()),
            &[],
            &Config::default(),
        );
        assert!(
            suggestions
                .iter()
                .all(|s| s.kind != SuggestionKind::StabilizePromptTail)
        );
    }

    #[test]
    fn stabilize_prompt_tail_needs_the_share_threshold() {
        let user = |hash: &str| msg("user", hash, "h", "t", None);
        let assistant = |hash: &str| msg("assistant", hash, "h", "t", None);
        let mut messages = vec![
            sys("s3", "head", "t3", None),
            user("u1"),
            assistant("a1"),
            user("u2"),
            assistant("a2"),
            user("u3"),
        ];
        let mut exchanges = vec![
            exchange(1, vec![sys("s1", "head", "t1", None), user("u1")]),
            exchange(
                2,
                vec![
                    sys("s2", "head", "t2", None),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                ],
            ),
            exchange(3, messages.clone()),
        ];
        let mut rows: Vec<Row> = (1..=3).map(|id| served_row(row(id), 100, 1000.0)).collect();
        rows[1].linked_to = Some(1);
        rows[1].break_cause = Some(BreakCause::SystemChanged);
        rows[2].linked_to = Some(2);
        rows[2].break_cause = Some(BreakCause::SystemChanged);
        for id in 4..=10u64 {
            messages.push(assistant(&format!("a{id}")));
            messages.push(user(&format!("u{id}")));
            exchanges.push(exchange(id, messages.clone()));
            let mut r = served_row(row(id), 100, 1000.0);
            r.linked_to = Some(id - 1);
            rows.push(r);
        }
        let suggestions = suggest(
            &exchanges,
            &table(rows, Vec::new()),
            &[],
            &Config::default(),
        );
        assert!(
            suggestions
                .iter()
                .all(|s| s.kind != SuggestionKind::StabilizePromptTail)
        );
    }

    fn rewrite_fixture() -> (Vec<Exchange>, Table) {
        let user = |hash: &str| msg("user", hash, "h", "t", None);
        let assistant = |hash: &str| msg("assistant", hash, "h", "t", None);
        let exchanges = vec![
            exchange(1, vec![sys("s1", "head", "t1", None), user("u1")]),
            exchange(
                2,
                vec![
                    sys("s2", "head", "t2", None),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                ],
            ),
            exchange(
                3,
                vec![
                    sys("s3", "HEAD2", "t3", None),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                    assistant("a2"),
                    user("u3"),
                ],
            ),
            exchange(
                4,
                vec![
                    sys("s3", "HEAD2", "t3", None),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                    assistant("a2"),
                    user("u3"),
                    assistant("a3"),
                    user("u4"),
                ],
            ),
        ];
        let mut rows: Vec<Row> = (1..=4).map(|id| served_row(row(id), 100, 1000.0)).collect();
        rows[1].linked_to = Some(1);
        rows[1].break_cause = Some(BreakCause::SystemChanged);
        rows[1].lost_client = Some(loss("system_changed", 300));
        rows[1].loss_measured = true;
        rows[2].linked_to = Some(2);
        rows[2].break_cause = Some(BreakCause::SystemChanged);
        rows[2].lost_client = Some(loss("system_changed", 300));
        rows[2].loss_measured = true;
        rows[3].linked_to = Some(3);
        rows[3].lost_client = Some(loss("system_changed", 200));
        rows[3].loss_measured = true;
        (exchanges, table(rows, Vec::new()))
    }

    fn system_changed_finding(rows: Vec<u64>) -> Finding {
        let mut f = finding(FindingKind::PrefixBreak);
        f.model = Some("m".into());
        f.client = Some("c".into());
        f.rows = rows;
        f.confidence = Confidence::High;
        f.evidence = json!({"break_cause": "system_changed", "broken": 3, "links": 3});
        f
    }

    #[test]
    fn stabilize_system_prompt_excludes_tail_only_breaks() {
        let (exchanges, table) = rewrite_fixture();
        let suggestions = suggest(
            &exchanges,
            &table,
            &[system_changed_finding(vec![2, 3, 4])],
            &Config::default(),
        );
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert_eq!(s.kind, SuggestionKind::StabilizeSystemPrompt);
        assert_eq!(s.rows, vec![3, 4]);
        assert_eq!(
            s.savings_tokens,
            Some(Measured {
                value: 500,
                source: Source::Server
            })
        );
        let range = s.savings_ms.unwrap();
        assert_eq!((range.low.value, range.high.value), (2000.0, 2000.0));
        assert_eq!(s.confidence, Confidence::High);
        assert!(!s.additive);
        assert_eq!(
            s.evidence,
            json!({"break_cause": "system_changed", "broken": 3, "links": 3})
        );
    }

    #[test]
    fn stabilize_system_prompt_skips_when_all_rows_are_tail_only() {
        let (exchanges, table) = rewrite_fixture();
        let suggestions = suggest(
            &exchanges,
            &table,
            &[system_changed_finding(vec![2])],
            &Config::default(),
        );
        assert!(
            suggestions
                .iter()
                .all(|s| s.kind != SuggestionKind::StabilizeSystemPrompt)
        );
    }

    fn volatile_fixture(texts: [Option<&str>; 2]) -> (Vec<Exchange>, Table) {
        let user = |hash: &str| msg("user", hash, "h", "t", None);
        let assistant = |hash: &str| msg("assistant", hash, "h", "t", None);
        let exchanges = vec![
            exchange(
                1,
                vec![sys("s1", "h1", "t1", Some("You are helpful.")), user("u1")],
            ),
            exchange(
                2,
                vec![sys("s2", "h2", "t2", texts[0]), user("u1"), assistant("a1")],
            ),
            exchange(
                3,
                vec![
                    sys("s3", "h3", "t3", texts[1]),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                ],
            ),
        ];
        let mut rows: Vec<Row> = (1..=3).map(|id| served_row(row(id), 100, 1000.0)).collect();
        rows[1].linked_to = Some(1);
        rows[1].break_cause = Some(BreakCause::SystemChanged);
        rows[1].lost_client = Some(loss("system_changed", 100));
        rows[1].loss_measured = true;
        rows[2].linked_to = Some(2);
        rows[2].break_cause = Some(BreakCause::SystemChanged);
        rows[2].lost_client = Some(loss("system_changed", 100));
        rows[2].loss_measured = true;
        (exchanges, table(rows, Vec::new()))
    }

    #[test]
    fn volatile_prompt_content_fires_on_date_patterns() {
        let (exchanges, table) =
            volatile_fixture([Some("Today is 2026-01-05."), Some("Date: 2026-01-06")]);
        let suggestions = suggest(&exchanges, &table, &[], &Config::default());
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert_eq!(s.kind, SuggestionKind::VolatilePromptContent);
        assert_eq!(s.rows, vec![2, 3]);
        assert_eq!(
            s.savings_tokens,
            Some(Measured {
                value: 200,
                source: Source::Server
            })
        );
        let range = s.savings_ms.unwrap();
        assert_eq!((range.low.value, range.high.value), (2000.0, 2000.0));
        assert_eq!(s.confidence, Confidence::Medium);
        assert!(!s.additive);
        assert_eq!(s.evidence, json!({"pattern": "iso_date", "breaks": 2}));
    }

    #[test]
    fn volatile_prompt_content_never_fires_without_text() {
        let (exchanges, table) = volatile_fixture([None, None]);
        let suggestions = suggest(&exchanges, &table, &[], &Config::default());
        assert!(suggestions.is_empty());
    }

    #[test]
    fn volatile_prompt_content_needs_two_matching_breaks() {
        let (exchanges, table) =
            volatile_fixture([Some("Today is 2026-01-05."), Some("no pattern here")]);
        let suggestions = suggest(&exchanges, &table, &[], &Config::default());
        assert!(
            suggestions
                .iter()
                .all(|s| s.kind != SuggestionKind::VolatilePromptContent)
        );
    }

    #[test]
    fn pattern_matchers() {
        let whole = |text: &str| pattern_name(text, (0, text.len()));
        assert_eq!(whole("Meeting on 2026-01-05"), Some("iso_date"));
        assert_eq!(whole("at 10:30"), Some("time"));
        assert_eq!(whole("at 10:30:45"), Some("time"));
        assert_eq!(whole("on Monday"), Some("weekday"));
        assert_eq!(whole("on monday"), Some("weekday"));
        assert_eq!(whole("in January"), Some("month"));
        assert_eq!(whole("see you today"), Some("today"));
        assert_eq!(whole("TOMORROW"), Some("tomorrow"));
        assert_eq!(whole("yesterday was fun"), Some("yesterday"));
        assert_eq!(whole("no pattern here"), None);
        assert_eq!(whole("call 555-1234"), None);
        assert_eq!(whole("version 1.2.3"), None);
        assert_eq!(whole("You may use tools"), None);
    }

    #[test]
    fn changed_region_isolates_the_edit() {
        assert_eq!(
            changed_region(
                "Meeting at 10:30. Be helpful.",
                "Meeting at 10:30. Be concise."
            ),
            (21, 28)
        );
        assert_eq!(
            changed_region("Today is Monday.", "Today is Tuesday."),
            (9, 13)
        );
        assert_eq!(changed_region("abc", "abcd"), (3, 4));
    }

    #[test]
    fn volatile_prompt_content_fires_on_trailing_digit_changes() {
        let user = |hash: &str| msg("user", hash, "h", "t", None);
        let assistant = |hash: &str| msg("assistant", hash, "h", "t", None);
        let exchanges = vec![
            exchange(
                1,
                vec![
                    sys("s1", "h1", "t1", Some("Current date: 2026-12-25")),
                    user("u1"),
                ],
            ),
            exchange(
                2,
                vec![
                    sys("s2", "h2", "t2", Some("Current date: 2026-12-26")),
                    user("u1"),
                    assistant("a1"),
                ],
            ),
            exchange(
                3,
                vec![
                    sys("s3", "h3", "t3", Some("Current date: 2026-12-27")),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                ],
            ),
        ];
        let mut rows: Vec<Row> = (1..=3).map(|id| served_row(row(id), 100, 1000.0)).collect();
        rows[1].linked_to = Some(1);
        rows[1].break_cause = Some(BreakCause::SystemChanged);
        rows[2].linked_to = Some(2);
        rows[2].break_cause = Some(BreakCause::SystemChanged);
        let suggestions = suggest(
            &exchanges,
            &table(rows, Vec::new()),
            &[],
            &Config::default(),
        );
        let volatile: Vec<&Suggestion> = suggestions
            .iter()
            .filter(|s| s.kind == SuggestionKind::VolatilePromptContent)
            .collect();
        assert_eq!(volatile.len(), 1);
        assert_eq!(
            volatile[0].evidence,
            json!({"pattern": "iso_date", "breaks": 2})
        );
    }

    #[test]
    fn volatile_catches_trailing_digit_changes() {
        let cases = [
            (
                "Current date: 2026-12-26",
                "Current date: 2026-12-27",
                "iso_date",
            ),
            ("Time: 10:30", "Time: 10:45", "time"),
            (
                "Start 2026-12-26T10:30:00Z",
                "Start 2026-12-26T10:31:00Z",
                "time",
            ),
            ("Today is Monday.", "Today is Tuesday.", "weekday"),
        ];
        for (prev, cur, expected) in cases {
            let region = changed_region(prev, cur);
            assert_eq!(
                pattern_name(cur, region),
                Some(expected),
                "{prev} -> {cur} (region {region:?})"
            );
        }
    }

    #[test]
    fn volatile_prompt_content_matches_only_the_changed_span() {
        let user = |hash: &str| msg("user", hash, "h", "t", None);
        let assistant = |hash: &str| msg("assistant", hash, "h", "t", None);
        let exchanges = vec![
            exchange(
                1,
                vec![
                    sys("s1", "h1", "t1", Some("Meeting at 10:30. Be helpful.")),
                    user("u1"),
                ],
            ),
            exchange(
                2,
                vec![
                    sys("s2", "h2", "t2", Some("Meeting at 10:30. Be concise.")),
                    user("u1"),
                    assistant("a1"),
                ],
            ),
            exchange(
                3,
                vec![
                    sys("s3", "h3", "t3", Some("Meeting at 10:30. Be brief.")),
                    user("u1"),
                    assistant("a1"),
                    user("u2"),
                ],
            ),
        ];
        let mut rows: Vec<Row> = (1..=3).map(|id| served_row(row(id), 100, 1000.0)).collect();
        rows[1].linked_to = Some(1);
        rows[1].break_cause = Some(BreakCause::SystemChanged);
        rows[2].linked_to = Some(2);
        rows[2].break_cause = Some(BreakCause::SystemChanged);
        let suggestions = suggest(
            &exchanges,
            &table(rows, Vec::new()),
            &[],
            &Config::default(),
        );
        assert!(
            suggestions
                .iter()
                .all(|s| s.kind != SuggestionKind::VolatilePromptContent)
        );
    }

    #[test]
    fn combined_loss_bound_counts_only_addressed_loss_once() {
        let mut r1 = served_row(row(1), 500, 1000.0);
        r1.loss_measured = true;
        r1.lost_client = Some(loss("system_changed", 400));
        let mut r2 = served_row(row(2), 500, 1000.0);
        r2.loss_measured = true;
        r2.lost_client = Some(loss("system_changed", 300));
        let mut r3 = served_row(row(3), 500, 1000.0);
        r3.loss_measured = true;
        r3.lost_client = Some(loss("system_changed", 100));
        r3.lost_external = Some(loss("other_conversation", 500));
        let mut r4 = served_row(row(4), 500, 1000.0);
        r4.loss_measured = true;
        r4.lost_external = Some(loss("side_call", 200));
        let rows = vec![r1, r2, r3, r4];
        let mk = |kind: SuggestionKind, ids: Vec<u64>| Suggestion {
            kind,
            model: Some("m".into()),
            client: None,
            rows: ids,
            savings_tokens: None,
            savings_ms: None,
            confidence: Confidence::Medium,
            additive: false,
            evidence: Value::Null,
        };
        let suggestions = vec![
            mk(SuggestionKind::StabilizePromptTail, vec![1, 2, 3]),
            mk(SuggestionKind::VolatilePromptContent, vec![1, 2]),
            mk(SuggestionKind::MoveSideCallsOffModel, vec![3, 4]),
            mk(SuggestionKind::RemoveUnusedTool, vec![1]),
        ];
        let bound = combined_loss_bound(&rows, &suggestions).unwrap();
        assert_eq!((bound.low.value, bound.high.value), (2000.0, 2000.0));
        assert!(combined_loss_bound(&rows, &[]).is_none());
    }

    #[test]
    fn remove_unused_tool_prices_only_evaluated_head_tokens() {
        let mut warm = served_row(row(1), 100, 1000.0);
        warm.composition.tools = Measured {
            value: 100,
            source: Source::Tokenizer,
        };
        let warm = reused(warm, 100);
        let mut cold = served_row(row(2), 100, 1000.0);
        cold.composition.tools = Measured {
            value: 100,
            source: Source::Proxy,
        };
        let cold = reused(cold, 0);
        let table = table(vec![warm, cold], Vec::new());
        let mut f = finding(FindingKind::UnusedTool);
        f.client = Some("c".into());
        f.context_tokens = Some(500);
        f.confidence = Confidence::High;
        f.evidence = json!({"tool": "ls", "offered": 2, "days": 20.0, "sessions": 6});
        let suggestions = suggest(&[], &table, &[f], &Config::default());
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert_eq!(s.kind, SuggestionKind::RemoveUnusedTool);
        assert_eq!(s.model, None);
        assert_eq!(s.client.as_deref(), Some("c"));
        assert_eq!(s.rows, vec![2]);
        assert_eq!(
            s.savings_tokens,
            Some(Measured {
                value: 1000,
                source: Source::Proxy
            })
        );
        let range = s.savings_ms.unwrap();
        assert_eq!((range.low.value, range.high.value), (1000.0, 1000.0));
        assert_eq!(range.low.source, Source::Estimate);
        assert_eq!(s.confidence, Confidence::High);
        assert!(!s.additive);
        assert_eq!(
            s.evidence,
            json!({"tool": "ls", "offered": 2, "schema_tokens": 500})
        );
    }

    #[test]
    fn remove_unused_tool_without_bulk_rate_has_no_ms() {
        let table = table(vec![row(1)], Vec::new());
        let mut f = finding(FindingKind::UnusedTool);
        f.client = Some("c".into());
        f.context_tokens = Some(500);
        f.evidence = json!({"tool": "ls", "offered": 10});
        let suggestions = suggest(&[], &table, &[f], &Config::default());
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert!(s.savings_tokens.is_some());
        assert!(s.savings_ms.is_none());
    }

    #[test]
    fn remove_unused_tool_needs_the_finding() {
        let table = table(vec![served_row(row(1), 100, 1000.0)], Vec::new());
        assert!(suggest(&[], &table, &[], &Config::default()).is_empty());
    }

    fn tool_usage() -> ToolUsage {
        ToolUsage {
            client: "c".into(),
            name: "ls".into(),
            schema_tokens: 1000,
            offered: 10,
            called: 0,
        }
    }

    #[test]
    fn shrink_tool_schema_uses_the_tool_usage_offered() {
        let mut r1 = served_row(row(1), 100, 1000.0);
        r1.composition.tools = Measured {
            value: 200,
            source: Source::Server,
        };
        let r1 = reused(r1, 0);
        let mut r2 = served_row(row(2), 100, 1000.0);
        r2.composition.tools = Measured {
            value: 200,
            source: Source::Server,
        };
        let r2 = reused(r2, 0);
        let mut usage = tool_usage();
        usage.offered = 2;
        let table = table(vec![r1, r2], vec![usage]);
        let mut f = finding(FindingKind::LargeToolSchema);
        f.client = Some("c".into());
        f.confidence = Confidence::High;
        f.evidence = json!({"tool": "ls", "schema_tokens": 1000, "threshold": 800});
        let suggestions = suggest(&[], &table, &[f], &Config::default());
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert_eq!(s.kind, SuggestionKind::ShrinkToolSchema);
        assert_eq!(s.model, None);
        assert_eq!(s.rows, vec![1, 2]);
        assert_eq!(
            s.savings_tokens,
            Some(Measured {
                value: 400,
                source: Source::Server
            })
        );
        let range = s.savings_ms.unwrap();
        assert_eq!((range.low.value, range.high.value), (2000.0, 2000.0));
        assert!(!s.additive);
        assert_eq!(
            s.evidence,
            json!({"tool": "ls", "schema_tokens": 1000, "threshold": 800, "offered": 2})
        );
    }

    #[test]
    fn shrink_tool_schema_needs_a_matching_tool_usage() {
        let table = table(vec![served_row(row(1), 100, 1000.0)], Vec::new());
        let mut f = finding(FindingKind::LargeToolSchema);
        f.client = Some("c".into());
        f.evidence = json!({"tool": "ls", "schema_tokens": 1000, "threshold": 800});
        assert!(suggest(&[], &table, &[f], &Config::default()).is_empty());
    }

    #[test]
    fn shrink_system_prompt_sums_rows_over_the_threshold() {
        let mut r1 = served_row(row(1), 100, 1000.0);
        r1.composition.system = Measured {
            value: 1000,
            source: Source::Tokenizer,
        };
        let r1 = reused(r1, 0);
        let mut r2 = served_row(row(2), 100, 1000.0);
        r2.composition.system = Measured {
            value: 900,
            source: Source::Estimate,
        };
        let r2 = reused(r2, 850);
        let table = table(vec![r1, r2], Vec::new());
        let mut f = finding(FindingKind::LargeSystemPrompt);
        f.model = Some("m".into());
        f.client = Some("c".into());
        f.rows = vec![1, 2];
        f.confidence = Confidence::High;
        f.evidence = json!({"system_tokens": 1000, "threshold": 800});
        let suggestions = suggest(&[], &table, &[f], &Config::default());
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert_eq!(s.kind, SuggestionKind::ShrinkSystemPrompt);
        assert_eq!(s.rows, vec![1, 2]);
        assert_eq!(
            s.savings_tokens,
            Some(Measured {
                value: 300,
                source: Source::Estimate
            })
        );
        let range = s.savings_ms.unwrap();
        assert_eq!((range.low.value, range.high.value), (1500.0, 1500.0));
        assert_eq!(s.confidence, Confidence::High);
        assert!(!s.additive);
        assert_eq!(
            s.evidence,
            json!({"system_tokens": 1000, "threshold": 800, "rows": 2})
        );
    }

    #[test]
    fn shrink_system_prompt_skips_when_no_row_is_over_the_threshold() {
        let mut r1 = row(1);
        r1.composition.system = Measured {
            value: 500,
            source: Source::Estimate,
        };
        let table = table(vec![r1], Vec::new());
        let mut f = finding(FindingKind::LargeSystemPrompt);
        f.model = Some("m".into());
        f.rows = vec![1];
        f.evidence = json!({"system_tokens": 500, "threshold": 800});
        assert!(suggest(&[], &table, &[f], &Config::default()).is_empty());
    }

    #[test]
    fn move_side_calls_off_model_sums_external_losses() {
        let mut r5 = served_row(row(5), 500, 1000.0);
        r5.cause = Some(Cause::SideCall);
        r5.lost_external = Some(loss("side_call", 400));
        let mut r6 = served_row(row(6), 500, 1000.0);
        r6.cause = Some(Cause::SideCall);
        r6.lost_external = Some(loss("side_call", 300));
        let mut r7 = served_row(row(7), 500, 1000.0);
        r7.cause = Some(Cause::OtherModel);
        r7.lost_external = Some(loss("other_model", 999));
        let table = table(vec![r5, r6, r7], Vec::new());
        let mut f = finding(FindingKind::SideCallOnConversationModel);
        f.model = Some("m".into());
        f.confidence = Confidence::Medium;
        f.evidence =
            json!({"side_calls": 2, "turns_after_side_calls": 3, "shapes": {"oneshot": 2}});
        let suggestions = suggest(&[], &table, &[f], &Config::default());
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert_eq!(s.kind, SuggestionKind::MoveSideCallsOffModel);
        assert_eq!(s.model.as_deref(), Some("m"));
        assert_eq!(s.client, None);
        assert_eq!(s.rows, vec![5, 6]);
        assert_eq!(
            s.savings_tokens,
            Some(Measured {
                value: 700,
                source: Source::Server
            })
        );
        let range = s.savings_ms.unwrap();
        assert_eq!((range.low.value, range.high.value), (1400.0, 1400.0));
        assert_eq!(s.confidence, Confidence::Medium);
        assert!(!s.additive);
        assert_eq!(
            s.evidence,
            json!({"side_calls": 2, "turns_after_side_calls": 3, "shapes": {"oneshot": 2}})
        );
    }

    #[test]
    fn move_side_calls_without_measured_loss_has_no_savings() {
        let mut r5 = row(5);
        r5.cause = Some(Cause::SideCall);
        let table = table(vec![r5], Vec::new());
        let mut f = finding(FindingKind::SideCallOnConversationModel);
        f.model = Some("m".into());
        f.evidence = json!({"side_calls": 1, "turns_after_side_calls": 1, "shapes": {}});
        let suggestions = suggest(&[], &table, &[f], &Config::default());
        assert_eq!(suggestions.len(), 1);
        let s = &suggestions[0];
        assert!(s.savings_tokens.is_none());
        assert!(s.savings_ms.is_none());
    }

    #[test]
    fn move_side_calls_needs_the_finding() {
        let mut r5 = served_row(row(5), 100, 1000.0);
        r5.cause = Some(Cause::SideCall);
        r5.lost_external = Some(loss("side_call", 400));
        let table = table(vec![r5], Vec::new());
        assert!(suggest(&[], &table, &[], &Config::default()).is_empty());
    }

    #[test]
    fn pricing_range_low_is_at_most_high() {
        let priced =
            |own: Option<f64>, tokens: f64, prefill: Option<f64>, bulk: Option<f64>| Priced {
                own,
                tokens,
                prefill,
                bulk,
            };
        let range = price_range(&[
            priced(Some(10.0), 100.0, None, Some(7.5)),
            priced(Some(5.0), 100.0, None, Some(7.5)),
        ])
        .unwrap();
        assert_eq!(range.low.value, 1250.0);
        assert_eq!(range.high.value, 1500.0);
        assert!(range.low.value <= range.high.value);
        assert_eq!(range.low.source, Source::Estimate);
        assert_eq!(range.high.source, Source::Estimate);
        let flat = price_range(&[priced(None, 100.0, None, Some(7.5))]).unwrap();
        assert_eq!((flat.low.value, flat.high.value), (750.0, 750.0));
        let overhead = price_range(&[priced(Some(10.0), 100.0, None, Some(7.5))]).unwrap();
        assert_eq!(overhead.high.value, 750.0);
        assert!(price_range(&[priced(Some(10.0), 100.0, None, None)]).is_none());
        assert!(price_range(&[]).is_none());
    }

    #[test]
    fn pricing_range_caps_each_row_at_its_prefill() {
        let priced =
            |own: Option<f64>, tokens: f64, prefill: Option<f64>, bulk: Option<f64>| Priced {
                own,
                tokens,
                prefill,
                bulk,
            };
        let range = price_range(&[
            priced(Some(5.0), 100.0, Some(500.0), Some(7.5)),
            priced(Some(5.0), 100.0, None, Some(7.5)),
        ])
        .unwrap();
        assert_eq!(range.low.value, 500.0 + 500.0);
        assert_eq!(range.high.value, 500.0 + 750.0);
    }

    #[test]
    fn suggestions_sort_deterministically() {
        let mk =
            |kind: SuggestionKind, high: Option<f64>, model: &str, evidence: Value| -> Suggestion {
                Suggestion {
                    kind,
                    model: Some(model.into()),
                    client: Some("c".into()),
                    rows: Vec::new(),
                    savings_tokens: None,
                    savings_ms: high.map(|value| SavingsRange {
                        low: Measured {
                            value,
                            source: Source::Estimate,
                        },
                        high: Measured {
                            value,
                            source: Source::Estimate,
                        },
                    }),
                    confidence: Confidence::Low,
                    additive: false,
                    evidence,
                }
            };
        let mut suggestions = [
            mk(
                SuggestionKind::MoveSideCallsOffModel,
                Some(100.0),
                "m",
                json!({"a": 1}),
            ),
            mk(
                SuggestionKind::StabilizePromptTail,
                Some(100.0),
                "m",
                json!({"a": 1}),
            ),
            mk(
                SuggestionKind::StabilizePromptTail,
                Some(100.0),
                "a",
                json!({"a": 1}),
            ),
            mk(
                SuggestionKind::StabilizePromptTail,
                None,
                "m",
                json!({"a": 1}),
            ),
            mk(
                SuggestionKind::StabilizePromptTail,
                Some(50.0),
                "m",
                json!({"a": 1}),
            ),
            mk(
                SuggestionKind::StabilizePromptTail,
                Some(100.0),
                "m",
                json!({"a": 2}),
            ),
        ];
        suggestions.sort_by(order);
        let keys: Vec<(u8, Option<f64>, String, String)> = suggestions
            .iter()
            .map(|s| {
                (
                    s.kind as u8,
                    s.savings_ms.map(|r| r.high.value),
                    s.model.clone().unwrap(),
                    s.evidence.to_string(),
                )
            })
            .collect();
        assert_eq!(
            keys,
            vec![
                (0, Some(100.0), "a".into(), "{\"a\":1}".into()),
                (0, Some(100.0), "m".into(), "{\"a\":1}".into()),
                (0, Some(100.0), "m".into(), "{\"a\":2}".into()),
                (6, Some(100.0), "m".into(), "{\"a\":1}".into()),
                (0, Some(50.0), "m".into(), "{\"a\":1}".into()),
                (0, None, "m".into(), "{\"a\":1}".into()),
            ]
        );
    }

    #[test]
    fn suggest_is_deterministic() {
        let (exchanges, table) = tail_fixture();
        let a = suggest(&exchanges, &table, &[], &Config::default());
        let b = suggest(&exchanges, &table, &[], &Config::default());
        assert_eq!(a, b);
    }

    #[test]
    fn every_suggestion_is_non_additive() {
        let (exchanges, table) = tail_fixture();
        let mut f = finding(FindingKind::UnusedTool);
        f.client = Some("c".into());
        f.context_tokens = Some(500);
        f.evidence = json!({"tool": "ls", "offered": 10});
        let suggestions = suggest(&exchanges, &table, &[f], &Config::default());
        assert!(suggestions.len() >= 2);
        assert!(suggestions.iter().all(|s| !s.additive));
    }
}

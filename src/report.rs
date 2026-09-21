use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::findings::Finding;
use crate::measured::Measured;
use crate::normalize::{Api, Normalized};
use crate::record::Record;
use crate::table::{Row, Table, ToolUsage};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub v: u32,
    pub window: Option<Window>,
    pub coverage: Coverage,
    pub servers: Vec<ServerFields>,
    pub time: Time,
    pub composition: CompositionTotals,
    pub tools: Vec<ToolUsage>,
    pub findings: Vec<Finding>,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub start_ms: i64,
    pub end_ms: i64,
    pub days: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Coverage {
    pub records: u64,
    pub analysed: u64,
    pub skipped: SkippedCounts,
    pub paths: BTreeMap<String, u64>,
    pub bad_lines: u64,
    pub turns: u64,
    pub turns_with_reuse: u64,
    pub turns_with_timing: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkippedCounts {
    pub not_chat: u64,
    pub error: u64,
    pub non_2xx: u64,
    pub unparsed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerFields {
    pub api: Api,
    pub fields: Vec<CountField>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountField {
    PromptTokens,
    CompletionTokens,
    ReusedTokens,
    EvaluatedTokens,
    PrefillMs,
    DecodeMs,
    LoadMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Time {
    pub prefill_ms: Option<Measured<f64>>,
    pub lost_ms: Option<Measured<f64>>,
    pub lost_tokens: u64,
    pub by_cause: BTreeMap<String, CauseTotal>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CauseTotal {
    pub tokens: u64,
    pub ms: Option<Measured<f64>>,
    pub rows: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CompositionTotals {
    pub system: u64,
    pub tools: u64,
    pub history: u64,
    pub new_content: u64,
}

pub(crate) fn assemble(
    records: &[Record],
    normalized: &Normalized,
    table: Table,
    findings: Vec<Finding>,
) -> Report {
    todo!(
        "W4: {} records, {} exchanges, {} rows, {} findings",
        records.len(),
        normalized.exchanges.len(),
        table.rows.len(),
        findings.len()
    )
}

impl Report {
    pub fn summary(&self) -> String {
        todo!("W4: summary of {} rows", self.rows.len())
    }
}

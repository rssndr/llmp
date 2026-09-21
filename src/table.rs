use serde::{Deserialize, Serialize};

use crate::Config;
use crate::measured::Measured;
use crate::normalize::{Api, Counts, Exchange};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub id: u64,
    pub api: Api,
    pub model: String,
    pub t_start_ms: i64,
    pub kind: RowKind,
    pub side_call_shape: Option<Shape>,
    pub session: u32,
    pub turn: Option<u32>,
    pub counts: Counts,
    pub composition: Composition,
    pub prefix_tokens: Option<u32>,
    pub break_cause: Option<BreakCause>,
    pub compaction: bool,
    pub predicted_reuse: Option<f64>,
    pub observed_reuse: Option<f64>,
    pub cause: Option<Cause>,
    pub lost_client: Option<Loss>,
    pub lost_external: Option<Loss>,
    pub side_calls_between: Vec<u64>,
    pub other_domains_between: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    Turn,
    SideCall,
    Stateless,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Summarise,
    Structured,
    Oneshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BreakCause {
    ToolsChanged,
    SystemChanged,
    HistoryRewritten,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Structural,
    SideCall,
    OtherModel,
    ServerReset,
    Undetermined,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Loss {
    pub cause: String,
    pub tokens: u32,
    pub ms: Option<Measured<f64>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Composition {
    pub system: Measured<u32>,
    pub tools: Measured<u32>,
    pub history: Measured<u32>,
    pub new_content: Measured<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolUsage {
    pub name: String,
    pub schema_tokens: u32,
    pub offered: u32,
    pub called: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Table {
    pub rows: Vec<Row>,
    pub tools: Vec<ToolUsage>,
}

pub(crate) fn build(exchanges: &[Exchange], config: &Config) -> Table {
    todo!(
        "W3: {} exchanges, gap {} ms",
        exchanges.len(),
        config.session_gap_ms
    )
}

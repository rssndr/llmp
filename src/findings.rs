use serde::{Deserialize, Serialize};

use crate::Config;
use crate::measured::Measured;
use crate::table::Table;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub kind: FindingKind,
    pub model: Option<String>,
    pub rows: Vec<u64>,
    pub lost_tokens: Option<u32>,
    pub lost_ms: Option<Measured<f64>>,
    pub context_tokens: Option<u32>,
    pub confidence: Confidence,
    pub evidence: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    SideCallOnConversationModel,
    PrefixBreak,
    ServerCacheLoss,
    OtherModelEviction,
    UnusedTool,
    LargeToolSchema,
    LargeSystemPrompt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

pub(crate) fn find(table: &Table, config: &Config) -> Vec<Finding> {
    todo!(
        "W4: {} rows, system threshold {}",
        table.rows.len(),
        config.thresholds.system_tokens
    )
}

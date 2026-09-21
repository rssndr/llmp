use serde::{Deserialize, Serialize};

use crate::record::Record;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TokenizeResult {
    pub counted: u64,
    pub warnings: Vec<String>,
}

pub fn enrich(records: &mut [Record], server: &str) -> TokenizeResult {
    todo!("W5: {} records against {server}", records.len())
}

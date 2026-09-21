mod ollama;
mod openai;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::measured::Measured;
use crate::record::{Output, Params, Record, StreamKind, ToolCall};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Api {
    #[serde(rename = "openai_chat")]
    OpenAiChat,
    #[serde(rename = "ollama_chat")]
    OllamaChat,
    #[serde(rename = "other")]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Counts {
    pub prompt_tokens: Option<Measured<u32>>,
    pub completion_tokens: Option<Measured<u32>>,
    pub reused_tokens: Option<Measured<u32>>,
    pub evaluated_tokens: Option<Measured<u32>>,
    pub prefill_ms: Option<Measured<f64>>,
    pub decode_ms: Option<Measured<f64>>,
    pub load_ms: Option<Measured<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Exchange {
    pub id: u64,
    pub t_start_ms: i64,
    pub api: Api,
    pub model: String,
    pub messages: Vec<Msg>,
    pub tools: Vec<ToolDef>,
    pub tools_hash: Option<String>,
    pub params: Params,
    pub counts: Counts,
    pub output: Output,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Msg {
    pub role: String,
    pub hash: String,
    pub chars: u32,
    pub tokens: Option<Measured<u32>>,
    pub head: String,
    pub tail: String,
    pub text: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToolDef {
    pub name: String,
    pub hash: String,
    pub chars: u32,
    pub tokens: Option<Measured<u32>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SkipReason {
    NotChat,
    Error,
    Non2xx,
    Unparsed,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Normalized {
    pub exchanges: Vec<Exchange>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Skipped {
    pub path: String,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Merged {
    pub body: Value,
    pub chunks: u32,
    pub bad_chunks: u32,
}

pub(crate) fn detect_api(path: &str) -> Api {
    match path.split('?').next().unwrap_or_default() {
        "/v1/chat/completions" => Api::OpenAiChat,
        "/api/chat" => Api::OllamaChat,
        _ => Api::Other,
    }
}

pub(crate) fn normalize_all(records: &[Record]) -> Normalized {
    todo!("W2: {} records", records.len())
}

#[cfg_attr(not(feature = "net"), allow(dead_code))]
#[cfg_attr(feature = "net", expect(dead_code))]
pub(crate) fn merge_stream(kind: StreamKind, raw: &[u8]) -> Merged {
    match kind {
        StreamKind::Sse => openai::merge_sse(raw),
        StreamKind::Ndjson => ollama::merge_ndjson(raw),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_detection_uses_the_path_only() {
        assert_eq!(detect_api("/v1/chat/completions"), Api::OpenAiChat);
        assert_eq!(detect_api("/v1/chat/completions?x=1"), Api::OpenAiChat);
        assert_eq!(detect_api("/api/chat"), Api::OllamaChat);
        assert_eq!(detect_api("/v1/completions"), Api::Other);
        assert_eq!(detect_api("/v1/models"), Api::Other);
        assert_eq!(detect_api("/api/generate"), Api::Other);
    }

    #[test]
    fn api_names() {
        assert_eq!(
            serde_json::to_string(&Api::OpenAiChat).unwrap(),
            "\"openai_chat\""
        );
        assert_eq!(
            serde_json::to_string(&Api::OllamaChat).unwrap(),
            "\"ollama_chat\""
        );
    }
}

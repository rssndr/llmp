use std::collections::BTreeMap;
use std::io::Cursor;

use llmp::{
    ExchangeError, MessageDigest, Output, Params, RECORD_VERSION, Record, RequestDigest,
    RequestRecord, ResponseDigest, ResponseRecord, StreamKind, TokenCounts, ToolCall, ToolDigest,
    read_jsonl, write_jsonl,
};
use serde_json::{Value, json};

fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn full_record(id: u64) -> Record {
    Record {
        v: RECORD_VERSION,
        id,
        conn: 4,
        t_start_ms: 1_788_595_135_123,
        t_first_byte_ms: Some(1_788_595_136_548),
        t_end_ms: 1_788_595_141_002,
        request: RequestRecord {
            method: "POST".into(),
            path: "/v1/chat/completions".into(),
            headers: headers(&[("content-type", "application/json"), ("user-agent", "t/1")]),
            body_bytes: 214,
            body: Some(json!({
                "model": "qwen",
                "stream": true,
                "messages": [
                    {"role": "system", "content": "You are \"helpful\".\nÜnïcödé ✓"},
                    {"role": "user", "content": [{"type": "text", "text": "hi"}]}
                ],
                "tools": [{"type": "function", "function": {"name": "read_file", "parameters": {}}}]
            })),
            body_text: None,
            digest: None,
        },
        response: Some(ResponseRecord {
            status: 200,
            headers: headers(&[("content-type", "text/event-stream")]),
            stream: Some(StreamKind::Sse),
            chunks: Some(412),
            bad_chunks: Some(0),
            body_bytes: 90_211,
            truncated: false,
            body: Some(json!({
                "choices": [{"message": {"role": "assistant", "content": "ok"}}],
                "usage": {"prompt_tokens": 1000, "completion_tokens": 2},
                "timings": {"cache_n": 900, "prompt_n": 100, "prompt_ms": 123.5, "predicted_ms": 40.25}
            })),
            body_text: None,
            digest: None,
        }),
        error: None,
        tokens: Some(TokenCounts {
            messages: BTreeMap::from([("9f2c000000000000".to_string(), 12)]),
            tools: BTreeMap::new(),
        }),
    }
}

fn digest_record(id: u64) -> Record {
    let mut usage = serde_json::Map::new();
    usage.insert("prompt_eval_count".into(), json!(512));
    usage.insert("prompt_eval_duration".into(), json!(1_500_000_000u64));
    Record {
        v: RECORD_VERSION,
        id,
        conn: 5,
        t_start_ms: 10,
        t_first_byte_ms: None,
        t_end_ms: 20,
        request: RequestRecord {
            method: "POST".into(),
            path: "/api/chat".into(),
            headers: BTreeMap::new(),
            body_bytes: 99,
            body: None,
            body_text: None,
            digest: Some(RequestDigest {
                model: Some("qwen3.6-35b".into()),
                params: Params {
                    max_tokens: Some(8),
                    response_format: false,
                    grammar: false,
                    stream: true,
                },
                messages: vec![MessageDigest {
                    role: "assistant".into(),
                    hash: "9f2c1d0e9f2c1d0e".into(),
                    chars: 24_011,
                    head: "a1b2a1b2a1b2a1b2".into(),
                    tail: "c3d4c3d4c3d4c3d4".into(),
                    tool_calls: vec![ToolCall {
                        id: None,
                        name: "ls".into(),
                    }],
                    tool_call_id: None,
                    name: None,
                }],
                tools: vec![ToolDigest {
                    name: "ls".into(),
                    hash: "0123456789abcdef".into(),
                    chars: 812,
                }],
                tools_hash: Some("fedcba9876543210".into()),
            }),
        },
        response: Some(ResponseRecord {
            status: 200,
            headers: BTreeMap::new(),
            stream: Some(StreamKind::Ndjson),
            chunks: Some(3),
            bad_chunks: Some(1),
            body_bytes: 300,
            truncated: true,
            body: None,
            body_text: None,
            digest: Some(ResponseDigest {
                usage,
                output: Output {
                    content_chars: 311,
                    reasoning_chars: 2044,
                    tool_calls: vec![ToolCall {
                        id: Some("c1".into()),
                        name: "read_file".into(),
                    }],
                },
            }),
        }),
        error: None,
        tokens: None,
    }
}

fn failed_record(id: u64) -> Record {
    Record {
        v: RECORD_VERSION,
        id,
        conn: 6,
        t_start_ms: 30,
        t_first_byte_ms: None,
        t_end_ms: 31,
        request: RequestRecord {
            method: "GET".into(),
            path: "/v1/models".into(),
            headers: BTreeMap::new(),
            body_bytes: 0,
            body: None,
            body_text: None,
            digest: None,
        },
        response: None,
        error: Some(ExchangeError::UpstreamUnreachable),
        tokens: None,
    }
}

fn text_record(id: u64) -> Record {
    let mut r = failed_record(id);
    r.error = None;
    r.response = Some(ResponseRecord {
        status: 502,
        headers: headers(&[("content-type", "text/plain")]),
        stream: None,
        chunks: None,
        bad_chunks: None,
        body_bytes: 11,
        truncated: false,
        body: None,
        body_text: Some("bad gateway".into()),
        digest: None,
    });
    r
}

fn write_all(records: &[Record]) -> Vec<u8> {
    let mut out = Vec::new();
    for r in records {
        write_jsonl(&mut out, r).unwrap();
    }
    out
}

#[test]
fn records_survive_a_round_trip() {
    let records = vec![
        full_record(1),
        digest_record(2),
        failed_record(3),
        text_record(4),
    ];
    let bytes = write_all(&records);
    let result = read_jsonl(Cursor::new(&bytes));
    assert!(result.bad_lines.is_empty(), "{:?}", result.bad_lines);
    assert_eq!(result.records, records);
    assert_eq!(write_all(&result.records), bytes);
}

#[test]
fn one_line_per_record() {
    let bytes = write_all(&[full_record(1), digest_record(2)]);
    let text = String::from_utf8(bytes).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.ends_with('\n'));
}

#[test]
fn records_are_sorted_by_id() {
    let bytes = write_all(&[failed_record(3), full_record(1), digest_record(2)]);
    let ids: Vec<u64> = read_jsonl(Cursor::new(bytes))
        .records
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, vec![1, 2, 3]);
}

#[test]
fn unmeasured_values_are_written_as_null() {
    let line = String::from_utf8(write_all(&[failed_record(1)])).unwrap();
    let value: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["t_first_byte_ms"], Value::Null);
    assert_eq!(value["response"], Value::Null);
    assert_eq!(value["request"]["body"], Value::Null);
    assert_eq!(value["error"], json!("upstream_unreachable"));
}

#[test]
fn bad_lines_are_reported_not_dropped() {
    let mut bytes = write_all(&[full_record(1)]);
    bytes.extend_from_slice(b"\nnot json\n");
    bytes.extend_from_slice(b"{\"v\":2,\"id\":9}\n");
    bytes.extend_from_slice(b"{\"id\":10}\n");
    bytes.extend_from_slice(b"{\"v\":1,\"id\":11}\n");
    bytes.extend(write_all(&[digest_record(2)]));
    let result = read_jsonl(Cursor::new(bytes));
    assert_eq!(result.records.len(), 2);
    let lines: Vec<usize> = result.bad_lines.iter().map(|b| b.line).collect();
    assert_eq!(lines, vec![3, 4, 5, 6]);
    assert!(result.bad_lines[1].error.contains("version 2"));
}

#[test]
fn missing_optional_fields_read_as_null() {
    let line = r#"{"v":1,"id":1,"conn":1,"t_start_ms":0,"t_end_ms":1,
        "request":{"method":"GET","path":"/","headers":{},"body_bytes":0}}"#
        .replace('\n', "");
    let result = read_jsonl(Cursor::new(line));
    assert!(result.bad_lines.is_empty(), "{:?}", result.bad_lines);
    let r = &result.records[0];
    assert_eq!(r.t_first_byte_ms, None);
    assert_eq!(r.response, None);
    assert_eq!(r.tokens, None);
}

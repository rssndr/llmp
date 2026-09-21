# llmp — architecture

This file says how llmp is built. `GOALS.md` says what it must do and
what it must not. When the two disagree, `GOALS.md` wins, and this file
gets fixed.

## 1. Overview

```
client ──HTTP──► llmp proxy ──HTTP──► model server
                     │
                     ▼ Record (one per exchange)
                   Sink ──► JSONL file / channel / callback
                     
Records ──► normalize ──► Exchange ──► table ──► Row[] ──► findings ──► Report
                                          (pure, no I/O)
```

There are two halves:

- **Capture** (`proxy`): an HTTP/1.1 reverse proxy. It forwards traffic
  unchanged and emits one `Record` per request/response exchange.
- **Analysis** (`analyze`): a pure function from records to a `Report`.
  It does no I/O, and the same input always gives the same output.

The only link between the two is the recording format (section 4). A
host can use either half on its own.

## 2. Crate layout

```
llmp/
  Cargo.toml
  src/
    lib.rs           public API re-exports, analyze(), format versions
    record.rs        Record and its parts, JSONL read/write, digest mode
    measured.rs      Measured<T> and Source
    hash.rs          FNV-1a 64, stable across platforms and versions
    normalize/
      mod.rs         Record -> Exchange, API detection
      openai.rs      /v1/chat/completions request + response (+ SSE merge)
      ollama.rs      /api/chat request + response (+ NDJSON merge)
    table.rs         Exchange[] -> Row[] (sessions, side-calls, prefix, reuse, loss)
    findings.rs      Row[] -> Finding[]
    report.rs        Report assembly and the short text summary
    proxy.rs         [feature net] reverse proxy, Sink trait, sinks
    tokenize.rs      [feature net] optional token enrichment from server endpoints
    main.rs          [feature cli] CLI
  tests/
    fixtures/<server>/*.jsonl   real recordings, one directory per server
    *.rs                        integration and golden tests
  docs/
    format.md        recording and report formats (the contract)
```

### Cargo features

| Feature | Enables | Dependencies |
|---|---|---|
| (none) | `analyze`, record I/O, normalization | `serde`, `serde_json` (with `float_roundtrip`, so reading a recording or report back gives exactly the numbers written) |
| `net` | `proxy`, `tokenize` | `tokio`, `hyper` 1.x, `hyper-util`, `http-body-util`, `bytes` |
| `cli` (default) | the `llmp` binary | `net` |

A host that only analyses recordings uses
`llmp = { version = "…", default-features = false }` and pulls in only
serde.

The crate uses Rust edition 2024, like hwprobe and modelfit. There is no
CLI framework: arguments are parsed by hand, as in the sibling crates.

## 3. Public API

```rust
pub const RECORD_VERSION: u32 = 1;
pub const REPORT_VERSION: u32 = 1;

pub fn analyze(records: &[Record], config: &Config) -> Report;
pub fn read_jsonl(reader: impl BufRead) -> ReadResult;
pub fn write_jsonl(writer: impl Write, record: &Record) -> io::Result<()>;

pub struct ReadResult { pub records: Vec<Record>, pub bad_lines: Vec<BadLine> }

pub struct Config {
    pub session_gap_ms: u64,
    pub thresholds: Thresholds,
}
impl Default for Config { … }

#[cfg(feature = "net")]
pub mod proxy {
    pub struct ProxyConfig {
        pub listen: SocketAddr,
        pub upstream: SocketAddr,
        pub body_mode: BodyMode,
        pub max_body_bytes: usize,
    }
    pub trait Sink: Send + Sync + 'static { fn record(&self, record: Record); }
    pub struct JsonlSink;
    impl JsonlSink {
        pub fn create(path: &Path) -> io::Result<JsonlSink>;
        pub fn close(self) -> io::Result<u64>;
    }
    impl<F: Fn(Record) + Send + Sync + 'static> Sink for F {}
    impl Sink for std::sync::mpsc::Sender<Record> {}
    pub async fn serve(config: ProxyConfig, sink: impl Sink,
                       shutdown: impl Future<Output = ()>) -> io::Result<()>;
    pub fn serve_blocking(config: ProxyConfig, sink: impl Sink) -> io::Result<()>;
}

#[cfg(feature = "net")]
pub mod tokenize {
    pub fn enrich(records: &mut [Record], server: &str) -> TokenizeResult;
}

impl Report { pub fn summary(&self) -> String; }
```

- `server` is a base URL string such as `http://127.0.0.1:8080`, so the
  crate needs no URL type.
- `summary` is public because the CLI is a separate binary target.
- `JsonlSink::create` appends to the file. `close` writes out the queue
  and returns the number of records written, or the first write error.
  Dropping the sink also writes out the queue, but loses the error.
- `analyze` sees records, not lines, so `coverage.bad_lines` is 0 in its
  result. A caller that read the records with `read_jsonl` sets it from
  `ReadResult::bad_lines`.

Every public data type derives `Serialize` and `Deserialize`, plus `Debug`
and `Clone`. `JsonlSink` holds a channel, so it is only `Debug`.

## 4. Recording format (v1)

The recording is JSON Lines: one `Record` per line, written when an
exchange ends. Records carry `id`s in arrival order. Lines can reach the
file out of `id` order, so readers must sort by `id`.

```json
{
  "v": 1,
  "id": 17,
  "conn": 4,
  "t_start_ms": 1788595135123,
  "t_first_byte_ms": 1788595136548,
  "t_end_ms": 1788595141002,
  "request": {
    "method": "POST",
    "path": "/v1/chat/completions",
    "headers": { "user-agent": "…", "content-type": "application/json" },
    "body_bytes": 214512,
    "body": { "…": "parsed JSON, when body_mode is full and the body is JSON" },
    "body_text": null,
    "digest": null
  },
  "response": {
    "status": 200,
    "headers": { "content-type": "text/event-stream" },
    "stream": "sse",
    "chunks": 412,
    "bad_chunks": 0,
    "body_bytes": 90211,
    "truncated": false,
    "body": { "…": "the response, with a stream merged into one JSON object" },
    "body_text": null,
    "digest": null
  },
  "error": null,
  "tokens": null
}
```

| Field | Rule |
|---|---|
| `id` | Increases per proxy process, starting at 1. |
| `conn` | Id of the client's TCP connection. |
| `t_*_ms` | Unix milliseconds. `t_first_byte_ms` is when the first response body byte arrived from upstream; `null` if none did. |
| `headers` | Only `user-agent`, `content-type`, `content-length`, `transfer-encoding`. Never auth headers. |
| `body` / `body_text` / `digest` | Exactly one is set, or all are `null` for an empty body. `body` is set when the body parses as JSON; `body_text` holds a non-JSON body as UTF-8 (lossy); `digest` is used in digest mode. |
| `response` | `null` when upstream never sent a response head. |
| `stream` | `"sse"`, `"ndjson"` or `null`. A streamed response is merged into a single object in `body` (section 6.3). |
| `chunks` / `bad_chunks` | Stream events, and those that didn't parse during the merge. `null` when not streamed. |
| `truncated` | `true` when the body was longer than `max_body_bytes`. The client still received the whole body. |
| `error` | `null`, or one of `upstream_unreachable`, `upstream_reset`, `client_disconnected`, `timeout`, `body_too_large`. `response` may be partly filled. See section 11 for when each is set. |
| `tokens` | `null`, or counts written by `tokenize::enrich`, keyed by message hash and tool hash (section 12). |

### Digest mode

In digest mode, bodies are replaced by what the analysis needs, and no
message text is kept. The request and the response each carry their own
digest. Only chat paths are digested, and only 2xx responses to them;
every other body is dropped (all three body fields `null`,
`body_bytes` still set).

```json
"request": { "digest": {
  "model": "qwen3.6-35b",
  "params": { "max_tokens": 8, "response_format": false, "grammar": false, "stream": true },
  "messages": [
    { "role": "system", "hash": "9f2c…", "chars": 24011, "head": "a1b2…", "tail": "c3d4…",
      "tool_calls": [], "tool_call_id": null, "name": null }
  ],
  "tools": [ { "name": "read_file", "hash": "…", "chars": 812 } ],
  "tools_hash": "…"
} }
"response": { "digest": {
  "usage": { "…": "every top-level field except choices/message, verbatim" },
  "output": { "content_chars": 311, "reasoning_chars": 2044,
              "tool_calls": [ { "id": "c1", "name": "read_file" } ] }
} }
```

A message's text is its content (text parts joined) followed by the
canonical JSON of its tool calls; `chars`, `head` and `tail` are taken
from it. Tool calls are `{id, name}` so that calls can be deduplicated
by id. The exact rules are in `docs/format.md`.

The digest functions live in `record.rs` (`request_digest`,
`response_digest`, `message_text`, `apply_digest`). Normalization uses
the same functions in full mode, so both modes give the same hashes.

`head` and `tail` are hashes of the first and last 256 characters. They
let the analysis see that two versions of a message share their start or
end without storing the text. When the full text is gone, the unchanged
share of an edited message (section 7.6) is estimated from them.

## 5. Measured values

Every number in the report that could come from more than one place is
a `Measured`:

```rust
pub struct Measured<T> { pub value: T, pub source: Source }
pub enum Source { Server, Tokenizer, Proxy, Estimate }
```

It serialises as `{"value": 1234, "source": "server"}`. A value nobody
measured is `Option::None`, which serialises as `null`. Never `0`.

| Source | Meaning |
|---|---|
| `server` | Reported by the model server in its response. |
| `tokenizer` | Counted by the server's tokenize endpoint (`tokenize::enrich`). |
| `proxy` | Measured by the proxy's own clock. |
| `estimate` | Characters ÷ 4, rounded up, at least 1 for non-empty text. |

## 6. Normalization

### 6.1 API detection

Detection uses the request path only:

| Path | API |
|---|---|
| `/v1/chat/completions` | `OpenAiChat` |
| `/api/chat` | `OllamaChat` |
| anything else | `Other`: counted in coverage, not analysed |

### 6.2 `Exchange`

```rust
pub struct Exchange {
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
pub struct Msg { role, hash, chars, tokens: Option<Measured<u32>>, head, tail,
                 text: Option<String>, tool_calls: Vec<ToolCall>, tool_call_id, name }
pub struct ToolDef { name, hash, chars, tokens: Option<Measured<u32>> }
pub struct Counts {
    pub prompt_tokens: Option<Measured<u32>>,
    pub completion_tokens: Option<Measured<u32>>,
    pub reused_tokens: Option<Measured<u32>>,
    pub evaluated_tokens: Option<Measured<u32>>,
    pub prefill_ms: Option<Measured<f64>>,
    pub decode_ms: Option<Measured<f64>>,
    pub load_ms: Option<Measured<f64>>,
}
```

A message's identity is its hash over role, content, tool calls (as
canonical JSON), name and tool_call_id. In full mode the hash is
computed from the body; in digest mode it is copied. `text` is kept in
full mode only, for the unchanged share in 7.6.

Entry points: `normalize_all(&[Record]) -> Normalized` (exchanges, plus
the path and `SkipReason` of every record that got no exchange) and
`merge_stream(StreamKind, &[u8]) -> Merged`, which the proxy calls.

### 6.3 Stream merging

- **SSE** (`data: {…}` lines, `data: [DONE]`): concatenate `delta.content`,
  `delta.reasoning_content` (also `delta.reasoning`), and merge
  `delta.tool_calls` by index. Keep the last `usage` and `timings` seen.
  The result has the shape of a non-streamed response.
- **NDJSON** (Ollama): concatenate `message.content` and
  `message.thinking`. Keep the counters from the final object
  (`done: true`).
- Skip lines that don't parse, and count them as `bad_chunks`.

### 6.4 Server fields → `Counts`

| Counts field | llama.cpp (`/v1/chat/completions`) | vLLM / LM Studio (OpenAI-compatible) | Ollama `/api/chat` | Ollama OpenAI-compatible |
|---|---|---|---|---|
| `prompt_tokens` | `usage.prompt_tokens`, else derived (rule 0) | `usage.prompt_tokens` | `prompt_eval_count` | `usage.prompt_tokens` (absent in streams) |
| `completion_tokens` | `usage.completion_tokens`, else `timings.predicted_n` | `usage.completion_tokens` | `eval_count` | `usage.completion_tokens` (absent in streams) |
| `reused_tokens` | `timings.cache_n` | `usage.prompt_tokens_details.cached_tokens` ⚠ | — | — |
| `evaluated_tokens` | `timings.prompt_n` | derived | — | — |
| `prefill_ms` | `timings.prompt_ms` | proxy TTFT ⚠ | `prompt_eval_duration` / 1e6 | proxy TTFT (streams only) |
| `decode_ms` | `timings.predicted_ms` | — | `eval_duration` / 1e6 | — |
| `load_ms` | — | — | `load_duration` / 1e6 | — |

The llama.cpp and Ollama columns are verified against the real
recordings in `tests/fixtures` (llama.cpp b10015, Ollama 0.32.14), in
W6. What they showed, against the first version of this table:

- **llama.cpp streams carry no `usage`** unless the client asks for
  `stream_options.include_usage`, which most don't. `timings` is still
  there, so the prompt total is derived (rule 0) and the completion
  count comes from `timings.predicted_n`.
- **Ollama's `prompt_eval_count` is the whole prompt**, cached or not:
  two identical requests both reported 459 while the prefill time fell
  from 125 ms to 22 ms. It is `prompt_tokens`, not `evaluated_tokens`;
  Ollama reports neither reused nor evaluated tokens, so no loss can be
  measured on Ollama (its prefill time is still reported). Older Ollama
  versions may have counted differently.
- **Ollama's OpenAI-compatible API** has no `prompt_tokens_details` and
  no `usage` in streams.

⚠ marks the vLLM / LM Studio column, which is still unverified: neither
server could be installed on the maintainer's machine. The README lists
them as unverified.

Derivation rules, applied in this order:

0. If `prompt_tokens` is unknown and both `reused` and `evaluated` are
   known, `prompt = reused + evaluated`, with the weaker of their
   sources. (A llama.cpp stream without `usage`.)
1. If exactly one of `reused` / `evaluated` is known, and so is
   `prompt_tokens`, derive the other as `prompt − known` (never below
   0). The derived value takes the same source.
2. **Proxy TTFT** (`t_first_byte_ms − t_start_ms`) is used as
   `prefill_ms` only when the response was streamed and the server gave
   no prefill time. Its source is `proxy`. It includes queueing, so it
   is an upper bound.
3. A non-streamed response's time to first byte covers the whole
   generation. It is never used as prefill time.

## 7. The table

`table::build(&[Exchange], &Config) -> Table`, where
`Table { rows: Vec<Row>, tools: Vec<ToolUsage> }`. The tool usage (the
report's `tools`) is built here so that findings read only the table.
One `Row` per analysed exchange, in `t_start_ms` order (ties broken by `id`). Every later
number reads from these rows.

### 7.1 Which exchanges are analysed

These are analysed: API `OpenAiChat` or `OllamaChat`, request parsed,
response status 2xx. All others are counted in `coverage` under a
reason, and get no row. The first reason that applies is used:

| Reason | When |
|---|---|
| `not_chat` | the path is not a chat API (also counted in `coverage.paths`) |
| `error` | the record has an `error`, or no response |
| `non_2xx` | the response status is not 2xx |
| `unparsed` | no request digest and no JSON body with a `messages` array |

A request that parsed with a response that didn't (for example a
truncated body) is still analysed: its counts are `null` and
`Exchange::ok` is `false`.

### 7.2 Weights

A message's weight is `tokens.value` when known, otherwise its estimate.
The tool block's weight is the sum of the tool definitions' weights.
The weights of one request are scaled to the server's `prompt_tokens`
when that is known (`scale = prompt_tokens / Σweights`). All token
figures in a row are in server units when the server gave a total.

The estimate is `ceil(chars / 4)`. The composition's source is
`tokenizer` when every weight of the request came from the tokenizer,
otherwise `estimate`. Scaling to the server's total does not make the
split a server number, so it never has source `server`.

### 7.3 Domains and sessions

- **Domain** = the `model` string of the request.
- **Session**: consecutive requests of one domain, split where the gap
  exceeds `session_gap_ms` (default 60 000). The gap runs from the
  latest end (`t_end_ms`) of the session's requests so far to the next
  start, so a long prefill never splits a conversation. `Exchange`
  carries `t_end_ms` for this. Session numbers start at 1 and follow
  the order in which sessions start, across domains.

### 7.4 Side-calls

A side-call is a request that runs beside the conversation, not part of
it. Each row gets `kind`: `turn`, `side_call` or `stateless`.

A request is a side-call when any one of these holds:

| Shape | Condition |
|---|---|
| `summarise` | No tools, ≤ 3 messages, user text > 90% of all text and > 20 000 chars. |
| `structured` | No tools, ≤ 3 messages, and `grammar`, `response_format`, or `0 < max_tokens ≤ 32`. |
| `oneshot` | No tools; within its domain, no other request continues it and it continues none (7.5); its system message differs from every system message of the domain's continuing requests; and the domain has at least one continuing pair. |

A **stateless domain** has ≥ 3 non-side-call requests, none of which
continues the one before, and a message count that never grows. Its
rows are `stateless`. They get no prefix analysis, because every
request is new by design.

### 7.5 Continuation

Request B continues request A when A's messages are a prefix of B's.
System messages are compared by role and position only. The last
message of A may differ if it is an assistant message, because a client
can append to the last assistant message. Roles must always match.

The assistant-only limit matters: without it, any `[system, user]`
request would "continue" any other request that starts with a system
message and a user message, since the system text is not compared.
That would make unrelated one-shot questions look like a conversation.

`oneshot` compares the first system message's hash, and a request with
no system message counts as having the system message "none". A
stateless domain's message counts never grow when each is ≤ the one
before. Continuation is checked for every pair in a domain, which is
O(n²) in the domain's request count; 5 000 requests of 100+ messages
take about 0.3 s (release build).

### 7.6 Links and prefix

A **link** joins two consecutive `turn` rows of one session. Side-calls
of the same domain between them are recorded as `side_calls_between`.
Requests of other domains between them are recorded as
`other_domains_between`.

For each link (prev, cur):

- **Tools first:** if `tools_hash` differs, the prefix is 0 and
  `break_cause = tools_changed`.
- Otherwise, walk the messages by index while their hashes are equal,
  and sum the weights: this is `prefix_tokens`. Add the tool block's
  weight, but only when at least the first message matched: chat
  templates render the tools inside or after the leading system
  message, so when that message changed the tools are not reusable
  either. (Found in W6: without this, a changed system prompt charged
  the tool block to the server as `server_empty`.)
- `break_cause`:
  - the walk stops inside the overlap: `system_changed` if that message
    is a system message, otherwise `history_rewritten`
  - cur is shorter than prev and matched up to its end:
    `history_rewritten`
  - otherwise `null`
- **Compaction:** `history_rewritten` where cur's weight is less than
  70% of prev's. Weights are cur's own; `prefix_tokens` uses cur's
  weights too, since the prefix is part of cur's prompt. This is marked `compaction: true`, and none of the
  loss is charged to the client.
- **Already sent** (for breaks that are not compactions): the tool block
  if its hash is the same, plus each message equal to prev's message at
  the same index, plus, for a message with the same role at the same
  index that was edited, its weight × its unchanged share. The unchanged
  share is (common prefix chars + common suffix chars) / chars, from the
  text in full mode, or from `head`/`tail` in digest mode (256 chars
  each when the hash matches, 0 when not). A message that moved (from
  an insertion or removal before it) is not counted: an edited
  message is one whose hash, and whose counterpart's hash, appear
  nowhere else in the other request. The common prefix and suffix do
  not overlap, and the share is taken over cur's message.

### 7.7 Reuse and cause

Only when the server reported reuse (`reused_tokens` known):

- `predicted = prefix_tokens / prompt_tokens`
- `observed = reused_tokens / prompt_tokens`
- `gap = predicted − observed`, in percentage points
- `cold = observed ≤ 5%`

`cause` is the first rule that matches:

1. `gap < −20` → `null` (the server reused more than predicted)
2. `|gap| ≤ 20` → `structural` if `break_cause`, else `null`
3. not `cold` → `structural` if `break_cause`, else `undetermined`
4. `side_calls_between` not empty → `side_call`
5. `other_domains_between` not empty → `other_model`
6. otherwise → `server_reset`

### 7.8 Loss

Only for a turn with a link, and only when `prompt_tokens`,
`reused_tokens`, `evaluated_tokens` and prefill time are all known.
`reused` is part of the formula, so without it there is no loss (Ollama
`/api/chat` has none, see 6.4). Such rows have `loss_measured: true`,
and every other row `false`: `false` means "not measured", not "no
loss".

```
reusable = prefix                        if break_cause is null or compaction
         = max(prefix, already_sent)     otherwise
lost     = clamp(reusable − reused, 0, evaluated)
client   = min(lost, max(0, reusable − max(prefix, reused)))  if break_cause and not compaction, else 0
external = lost − client                 only if cause ∈ {side_call, other_model, server_reset, undetermined}, else 0
```

A `Loss` is only set when its tokens round to at least 1; on a row with
`loss_measured: true`, a `null` loss means nothing was lost.

`client` is charged to `break_cause`. `external` is charged to `cause`,
and for `server_reset` and `undetermined` it is refined by where reuse
stopped:

| Kind | Condition (`head` = tool block + leading system messages, in server units) |
|---|---|
| `server_empty` | `reused < 128` |
| `server_head_only` | `reused ≤ head × 1.15` |
| `server_rollback` | otherwise: reuse ended inside this conversation's history |

### 7.9 Time

```
own_rate  = prefill_ms / evaluated                    (this request)
bulk_rate = Σ prefill_ms / Σ evaluated                over the domain's requests with evaluated ≥ 50 and server-sourced prefill
per_token = min(own_rate, bulk_rate)                  own_rate when no bulk rate exists
lost_ms   = lost × per_token
```

`lost_ms` takes the source of `prefill_ms`, so a loss timed by proxy
TTFT is reported as `proxy`.

### 7.10 `Row`

```rust
pub struct Row {
    pub id: u64, pub api: Api, pub model: String, pub t_start_ms: i64,
    pub kind: RowKind, pub side_call_shape: Option<Shape>,
    pub session: u32, pub turn: Option<u32>,
    pub counts: Counts,
    pub composition: Composition,
    pub prefix_tokens: Option<u32>, pub break_cause: Option<BreakCause>, pub compaction: bool,
    pub predicted_reuse: Option<f64>, pub observed_reuse: Option<f64>, pub cause: Option<Cause>,
    pub lost_client: Option<Loss>, pub lost_external: Option<Loss>,
    pub side_calls_between: Vec<u64>, pub other_domains_between: Vec<u64>,
    pub loss_measured: bool,
}
pub struct Loss { pub cause: String, pub tokens: u32, pub ms: Option<Measured<f64>> }
pub struct Composition { system, tools, history, new_content: Measured<u32> }
```

`history` = messages inside the prefix, minus the system messages;
`new_content` = messages after the prefix. The first request of a
session has no prefix, so all of it is `new_content`. `system` counts
every system message, wherever it is. Side-calls and stateless rows
have no prefix either.

`turn` numbers the turns of a session from 1; it is `null` for
side-calls and stateless rows.

### 7.11 Tool usage

Per tool name, over all rows: `offered` is the number of requests that
offered it, `schema_tokens` the largest weight it had (server units),
and `called` the number of distinct calls. Calls are read from the
responses and from the assistant messages sent back in history, and
deduplicated by call id. A call with no id (Ollama gives none) is only
counted from the response, since the same call in history can't be
matched to it. Calls to tools that were not offered are not counted.
The list is sorted by name.

## 8. Findings

Findings are typed data, with no prose advice. The host phrases them.

```rust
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
```

| Kind | Raised when | Size |
|---|---|---|
| `side_call_on_conversation_model` | A domain has both turns and side-calls | Loss of rows with cause `side_call` |
| `prefix_break` (one per `break_cause`) | ≥ 25% of links in sessions of ≥ 3 requests break the prefix | Client loss |
| `server_cache_loss` (one per kind) | ≥ 2 rows of that kind | External loss |
| `other_model_eviction` | ≥ 2 rows with cause `other_model` | External loss |
| `unused_tool` | A tool offered on requests and never called | Schema tokens per request |
| `large_tool_schema` | One tool's schema > `thresholds.tool_schema_tokens` (800) | Tokens above the threshold |
| `large_system_prompt` | System prompt > `thresholds.system_tokens` (800) | Tokens above the threshold |

Details:

- Every finding except the tool ones is per model (`model` is set).
  `unused_tool` and `large_tool_schema` are per tool, with `model:
  null` and `rows: []`, since rows don't record which tools they
  offered.
- `side_call_on_conversation_model`: `rows` are the side-calls. Its
  size is the loss of turns with cause `side_call`, measured over the
  turns that followed side-calls. A size of 0 is a real result: the
  server kept the conversation's cache (llama.cpp can, e.g. with
  several slots or its host-memory prompt cache).
- `prefix_break`: a link is a turn with a prefix in a session of ≥ 3
  rows; the share is taken per `break_cause`. Compactions are not
  breaks.
- `large_system_prompt`: the size is the largest system prompt of the
  model; `rows` are the requests over the threshold.
- `lost_tokens` is `null` when none of the finding's rows had a
  measured loss. `lost_ms` adds up the rows that could be timed; when
  some could not, `evidence.untimed_rows` says how many.

**Confidence.**

- A finding sized by the loss (the first four kinds) is `high` when ≥ 5
  of its rows had a measured loss (`Row::loss_measured`), `medium` for
  1 to 4, and `low` for none: then the finding is certain but its size
  is unknown.
- `unused_tool` rests on absence, so it is only as strong as the time
  observed: `high` at ≥ 14 days and ≥ 5 sessions, `medium` at ≥ 7 days,
  `low` otherwise.
- `large_system_prompt` and `large_tool_schema` are `high` when the
  sizes came from the server's total or the tokenizer, `medium` when
  they are estimates from characters.

**Tool calls** are counted from the assistant `tool_calls` in responses
and in re-sent history, deduplicated by call id.

Findings are sorted by confidence, then `lost_ms`, then
`context_tokens`, then kind, model and evidence, so the order is
deterministic.

## 9. Report (v1)

```json
{
  "v": 1,
  "window": { "start_ms": 0, "end_ms": 0, "days": 3 },
  "coverage": {
    "records": 0, "analysed": 0,
    "skipped": { "not_chat": 0, "error": 0, "non_2xx": 0, "unparsed": 0 },
    "paths": { "/v1/models": 12 },
    "bad_lines": 0,
    "turns": 0, "turns_with_reuse": 0, "turns_with_timing": 0
  },
  "servers": [ { "api": "openai_chat", "fields": ["reused_tokens", "evaluated_tokens", "prefill_ms"] } ],
  "time": {
    "prefill_ms": { "value": 0, "source": "server" },
    "lost_ms": { "value": 0, "source": "server" },
    "lost_tokens": 0,
    "by_cause": { "side_call": { "tokens": 0, "ms": { "value": 0, "source": "server" }, "rows": 0 } }
  },
  "composition": { "system": 0, "tools": 0, "history": 0, "new_content": 0 },
  "tools": [ { "name": "", "schema_tokens": 0, "offered": 0, "called": 0 } ],
  "findings": [],
  "rows": []
}
```

- `window` is `null` when there are no records; `days` is fractional.
- `time.lost_ms` is `null` when no row has `loss_measured`. Otherwise
  it is the sum of the losses' times (possibly 0), with the weakest
  source of the rows' prefill times.
- `time.prefill_ms` adds up every row's prefill time.
- `coverage.turns_with_reuse` / `turns_with_timing` count turns with
  `reused_tokens` / `prefill_ms`.
- `coverage.bad_lines` is set by the caller that read the files (see
  section 3); `llmp analyze` does.
- `servers[].fields` lists the `Counts` fields that server actually
  reported in this recording (source `server`, so proxy-timed
  prefill is not listed). It tells the host which numbers exist
  instead of leaving it to guess.

### Short summary (CLI text)

At most about 15 lines:

1. time lost and the share of total prefill time
2. the top three causes
3. coverage in one line
4. the top three findings as one-line labels

The labels are defined once, in `report.rs`.

## 10. CLI

```
llmp proxy --upstream HOST:PORT [--listen HOST:PORT] [--out FILE] [--digest] [--max-body BYTES]
llmp analyze FILE... [--json] [--tokenize URL] [--gap-seconds N]
llmp --version
```

- `--listen` defaults to `127.0.0.1:8080`. `--out` defaults to
  `./llmp-<unix seconds>.jsonl`.
- `proxy` prints one line when it starts (listen → upstream, output
  file), then nothing until Ctrl+C, when it prints a one-line count.
- `analyze` reads all files, sorts the records by
  `(t_start_ms, file, id)`, and prints the short summary, or the full
  report as JSON with `--json`. Bad lines are reported on stderr as
  `file:line: error` and counted in `coverage.bad_lines`.
- Record ids restart at 1 in every recording, so with more than one
  file `analyze` renumbers the records 1, 2, … in the merged order;
  row ids then refer to that order. With one file, ids are kept.
- `--gap-seconds` sets `session_gap_ms`.
- Exit codes: `0` success, `1` runtime error, `2` usage error.

## 11. Proxy design

- tokio + hyper 1.x, HTTP/1.1, one task per connection, keep-alive
  supported. Each client connection gets its own upstream connection
  (hyper's low-level `client::conn::http1`), opened on its first
  request and reused while both stay open. When a reused upstream
  connection turns out to be closed before the request was written, the
  proxy reconnects and sends it once more; a request that may have
  reached the server is never sent twice.
- **The request body is read fully**, then forwarded unchanged. Local
  chat bodies are at most a few MB.
- **The response is streamed to the client as it arrives**, chunk by
  chunk, and a copy of each chunk goes into the record buffer. The
  client never waits on recording.
- **Hop-by-hop headers are handled per RFC 9110.** All others, body
  bytes and status go through unchanged.
- **The record is emitted when the exchange ends:** on body end, error
  or client disconnect. A failure still produces a record with `error`
  set:

  | `error` | When | Client gets |
  |---|---|---|
  | `upstream_unreachable` | connecting to upstream failed | `502`, empty body |
  | `timeout` | connecting took more than 10 s | `502`, empty body |
  | `upstream_reset` | upstream closed or failed before or during the response | `502` before the response head; a cut-off body after it |
  | `client_disconnected` | the client went away before it had the whole response | — |
  | `body_too_large` | the request body was over `max_body_bytes`: it is still forwarded, but not stored (`body_bytes` says how big it was) | the upstream response |

  There is no timeout on a response: a long prefill is normal, and the
  client decides how long to wait.
- **Bodies are stored after the exchange**, off the connection task:
  JSON is parsed, streams are merged (6.3, via
  `normalize::merge_stream`), and digest mode is applied. A body with a
  stream content type that yields no event is kept as `body_text`.
  `text/event-stream` is SSE; a content type containing `ndjson` is
  NDJSON.
- **The sink is called off the forwarding path,** on tokio's blocking
  pool, so a slow sink never stalls a connection task. `JsonlSink`
  writes from a dedicated thread through a bounded channel (1024
  records) and flushes after each record. A record is sent only after
  the client has its whole response. When the channel is full, the send
  waits instead of dropping the record: the next request on the same
  connection waits until the previous record has been handed to the
  sink, but a response already under way never waits.
- **Shutdown** stops accepting, closes idle connections, and waits for
  the exchanges under way to end and for their records to reach the
  sink. `serve` returns only then. `serve_blocking` shuts down on
  Ctrl+C.
- **Ids:** `id` is taken when the request arrives, so ids follow arrival
  order. `conn` counts accepted connections from 1.

## 12. Token enrichment (`tokenize`)

Optional, and only in full mode. For each distinct message hash and tool
definition with no token count, the text is sent to the server's
tokenize endpoint:

- llama.cpp: `POST /tokenize {"content": …, "add_special": false}`
- Ollama: `POST /api/tokenize {"model": …, "text": …}` where it exists.
  This request shape is a guess: current Ollama releases have no such
  endpoint, so this path is unverified.

The first text decides the endpoint: `/tokenize` is tried first, then
`/api/tokenize`. A reply counts when it is 2xx with a `tokens` array; its
length is the count. Results are cached by hash, written to each
record's `tokens` (section 4), and get source `tokenizer`.

- **Texts** are the ones the analysis uses: a message's text (content
  plus the canonical JSON of its tool calls, see 4) and a tool's
  canonical JSON. Empty texts count 0 and are not sent. The counts are
  raw, without the chat template's tokens; the table scales every
  request to the server's `prompt_tokens` anyway (7.2).
- **Idempotent:** texts that already have a count are not sent again.
- **Fallback:** a bad URL, an unreachable server or a server with
  neither endpoint gives a warning in `TokenizeResult` and leaves the
  estimates in place. A text the server refuses keeps its estimate and
  is counted in a warning. If the connection is lost midway, the texts
  counted so far are kept.
- Digest-mode records have no text; they are skipped with a warning.
  A recording with several models is counted with the one tokenizer
  the server has, with a warning.
- `enrich` is blocking. It runs its requests on its own thread with its
  own runtime, so it can be called from inside an async host too.
  Only `http://` URLs are accepted; a path in the URL is kept as a
  prefix (`http://host/llama` → `/llama/tokenize`).

`llmp analyze --tokenize URL` prints the warnings and the number of
texts counted on stderr, then analyses the enriched records. Nothing is
written back to the recording.

## 13. Testing

- **Unit tests** per module, including the rule tables in sections 6–8,
  each with the edge cases named there.
- **Invariant tests** over every fixture (`tests/fixtures.rs`):
  - every row has `lost ≤ evaluated`
  - every number is finite, and there is no `-0.0`
  - a row with `loss_measured` has every counter the loss needs, and a
    row without it has no loss
  - a stream merges to the same `prompt_tokens` and
    `completion_tokens` as the non-streamed response for the same
    request, where both are known, and to an object with the same keys
  - the full and digest recordings of the same traffic give the same
    rows, apart from the size of client losses (digest mode estimates
    an edited message's unchanged share from `head`/`tail`)
- **Fixtures** are real recordings made with `llmp proxy`, in
  `tests/fixtures/<server>/`, played by `tests/fixtures/drive.py` (see
  its README). Each directory has a `README.md` giving the server
  version, the model and what the recording shows. Every recording goes
  through `tests/fixtures/redact.py` before it is committed.
- **Golden tests**: `analyze(fixture)` compared, as text, with a
  checked-in `*.report.json`. `LLMP_UPDATE_GOLDEN=1 cargo test --test
  fixtures` rewrites them. A change to a golden file must be explained
  in the commit.
- **Proxy tests** against an in-process fake upstream: streamed,
  non-streamed, chunked, keep-alive with several requests, upstream down,
  client disconnect mid-stream.

## 14. Code rules

- No comments and no docstrings. Names carry meaning; the docs carry
  the reasons.
- No `unwrap()` outside tests. Errors are typed or `io::Error`.
- `cargo fmt` and `cargo clippy -- -D warnings` pass.
- Keep the public API small. Anything not in section 3 is `pub(crate)`.

## 15. Work packages

The packages marked "parallel" can run at the same time once W0 is
merged. Each one owns its files and must not change the types that W0
defines without a note in this file.

| # | Package | Owns | Depends on | Done when |
|---|---|---|---|---|
| W0 | Skeleton and types | `Cargo.toml`, `lib.rs`, `record.rs`, `measured.rs`, `hash.rs`, all type definitions of sections 4–10 with `todo!()` bodies, `docs/format.md` | — | builds for all feature sets; JSONL round-trip test passes |
| W1 | Proxy | `proxy.rs`, CLI `proxy` | W0 | the proxy tests in section 13 pass; a real client works through it |
| W2 | Normalization | `normalize/*` | W0 | the section 6 tables are covered by unit tests; SSE and NDJSON merge tests pass (the merges were done in W1, which needed them) |
| W3 | Table | `table.rs` | W0 | the section 7 rules are covered by unit tests on synthetic `Exchange`s |
| W4 | Findings, report, CLI analyze | `findings.rs`, `report.rs`, CLI `analyze` | W0 | `analyze` runs end to end on a synthetic recording |
| W5 | Tokenize enrichment | `tokenize.rs`, `--tokenize` | W0 | works against llama.cpp; the fallback path is tested |
| W6 | Real fixtures and golden tests | `tests/fixtures`, golden tests; corrections to the section 6.4 table | W1, W2, W3, W4 | one fixture per server; every ⚠ in 6.4 resolved (done for llama.cpp and Ollama; vLLM and LM Studio could not be installed and stay ⚠) |
| W7 | README | `README.md` | W4 | install, the two commands, the library example, a link to `docs/format.md` |

W1–W5 are parallel. W6 needs real servers: llama.cpp is available on
the maintainer's machine; the others are recorded where they can be
installed. Any server that can't be covered is listed as "unverified"
in the README.

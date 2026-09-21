# llmp — goals

## What it is

A component that measures how well a local LLM setup uses its model. It
sits between any client and any local model server, records the traffic,
and turns it into structured findings: how much time goes to
re-processing prompts, why, and what each request is made of.

It belongs to the same family as [hwprobe](https://github.com/4ndrearossetti/hwprobe)
(what can this machine run?) and
[modelfit](https://github.com/4ndrearossetti/modelfit) (which model
should it run?). llmp answers the next question: **how well is the
running setup using it?** Like them, it is a building block for bigger
tools, and it is also usable on its own.

## Shape

- **A Rust crate:** a library plus a thin CLI, published to crates.io,
  installed with `cargo install llmp`.
- **Library:**
  - `llmp::analyze(&records) -> Report`: pure, serde-serialisable, no
    I/O.
  - The proxy as a function that sends each record to a sink the host
    provides: a file, a channel, a callback.
- **CLI:**
  - `llmp proxy` records to a file.
  - `llmp analyze <file>` prints a short summary, or the full report with
    `--json`.
- **Two versioned JSON formats are the contract:**
  - the **recording:** JSON Lines, one request/response exchange per line
  - the **report**

  Both are documented and stable, so a tool in any language can produce
  or consume them without linking the crate.

## v1 must do

1. **HTTP proxy for local servers.** Streamed and non-streamed responses,
   nothing lost silently, and the records keep the server's own numbers
   (usage, timings, cache counters) as they came.
2. **Record full request and response bodies by default,** with an option
   to keep only a digest (hashes and sizes) for long-running captures.
3. **Read the servers' cache and timing data:** llama.cpp, Ollama
   (OpenAI-compatible and native `/api/chat`), LM Studio, vLLM. When a
   server doesn't report something, the report says it wasn't measured.
4. **Report**, built from one table with one row per request:
   - **Time lost** to re-processing prompts the server had already seen,
     by cause: a side-call on the same model, the client changing its
     prompt, or the server dropping or rolling back its cache (by where
     reuse stopped).
   - **Composition** of each request: system prompt, tool schemas,
     history, new content. Also tools never called.
   - **Findings:** typed (kind, evidence, affected requests, size), for
     the host to rank, phrase or act on.
   - **The per-request table itself,** so hosts can build their own
     views.
5. **Token counts:** the server's numbers first. Where the server gives
   none, ask its tokenize endpoint on request. Otherwise estimate from
   characters, and mark it as an estimate.

## v1 won't do

- Launch agents, or set environment variables for them
- Setup-specific advice (naming particular agents, servers or config
  keys)
- Hosted APIs over HTTPS
- Anthropic-format (`/v1/messages`) clients
- Several models on one server (residency, eviction between models):
  later
- Before/after comparison: later, if at all
- Editing anyone's config files
- Telling apart several clients that share one port

## Rules

- **"Not measured" is not zero.** A missing value is `null` in the JSON,
  never `0`.
- **The server's own numbers beat estimates.** Every number says where it
  came from.
- **One table, one row per request.** Every number and finding reads
  from it, so two outputs can never disagree about the same request.
- **A loss is never larger than what the server actually re-evaluated.**
  Small re-evaluations are not charged the server's fixed overhead.
- **Nothing is dropped silently.** The report says what couldn't be read.
- **The proxy only observes.** It never changes a request or a response.
- **No comments or docstrings in the code.** The explanations live in
  the docs.
- **Test against real captures,** not only synthetic ones.

## Decided

| Question | Decision |
|---|---|
| Stack | Rust (library + CLI), like hwprobe/modelfit |
| Capture | HTTP proxy |
| Recording contents | Full bodies by default, digest mode as an option |
| Per-request table | Part of the report |
| Token counts | Server first, tokenize endpoint on request, estimate as fallback (marked) |
| Several models on one server | Later |
| Before/after comparison | Later, if at all |
| Live or end-of-run | Up to the host: the component produces records and reports |
| Name | llmp |

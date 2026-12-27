# llama.cpp (live drive, two agents)

- Server: llama.cpp version 10015 (5d3321c), `llama-server -m gemma-4-E2B-it-qat-UD-Q4_K_XL.gguf -c 8192 -ngl 99 --no-webui`
  (one slot, all layers on GPU)
- Model: gemma-4-E2B-it, QAT Q4_K_XL
- Session: `drive2.py http://127.0.0.1:PORT` through an `llmp proxy`
  (full mode for `session.jsonl`, `--digest` for `session-digest.jsonl`),
  recorded 2026-12-26 and redacted with `redact.py`.

What it shows (two concurrent agents through one proxy):

- `real-agent/1`: six turns, all five tools offered, the date at the end
  of the system prompt changed before turns 2-5 (four `system_changed`
  breaks, tail-only), a title side-call after turn 1.
- `real-agent/2`: three interleaved turns with a tool subset, a second
  client sharing the model.
- Both also sent `/v1/models` and a request for `no-such-model` (the
  server answered it, so it forms its own domain).

Verified against this recording: `stabilize_prompt_tail` and
`volatile_prompt_content` fire on the full recording, only the former on
the digest one; tool-removal suggestions, the side-call finding, ctx
percentiles and peak parallel conversations all come out of real server
counters (`timings.cache_n` / `prompt_n` / `prompt_ms`).

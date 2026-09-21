# llama.cpp

- Server: llama.cpp version 10015 (5d3321c), `llama-server -m gemma-4-E2B-it-qat-UD-Q4_K_XL.gguf -c 8192`
  (defaults otherwise: 4 slots, unified KV cache)
- Model: gemma-4-E2B-it, QAT Q4_K_XL, on an RTX 3070 Ti Laptop GPU
- Session: `drive.py --api openai --model gemma`

Both files record the same traffic: the driver talked to a digest-mode
proxy (`session.digest.jsonl`), which forwarded to a full-mode proxy
(`session.jsonl`), which forwarded to the server.

What it shows:

- Streamed responses carry `timings` but no `usage` (the client did not
  ask for `stream_options.include_usage`), so `prompt_tokens` comes from
  `cache_n + prompt_n` and `completion_tokens` from `predicted_n`.
- Changing the date at the end of the system prompt made the server
  re-evaluate the whole prompt (`cache_n` 0 on turn 4), likely because
  of the model's sliding-window attention. All 594 tokens are charged to
  `system_changed`.
- The side-call cost nothing: with 4 slots it did not evict the
  conversation.
- The server answers a request for an unknown model name with its one
  model, so there is no non-2xx record.

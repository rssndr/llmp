# Ollama, OpenAI-compatible API

- Server: Ollama 0.32.14, same model as `../ollama`
- Session: `drive.py --api openai --model llmp-gemma`

What it shows:

- `usage` has `prompt_tokens` and `completion_tokens`, without
  `prompt_tokens_details`: reuse is not reported.
- Streamed responses carry no `usage` at all, so streamed rows have no
  token counts from the server; their prefill time is the proxy's time
  to first byte (source `proxy`).
- The unknown model answers 404 and is counted as `non_2xx`.

# llama.cpp (big-model soak, three agents)

- Server: llama.cpp 1.1.1-dev (build 12980, commit a4e5552db),
  `llama-server -m Sage-A1.5-Q4_K_M.gguf -c 32768 -ngl 99 -ncmoe 33 -ub 2048
  --cache-type-k q8_0 --cache-type-v q8_0 --no-webui` (one slot, experts on CPU)
- Model: Sage-A1.5, Q4_K_M, 35B MoE (qwen35moe architecture), reasoning model
  driven with `chat_template_kwargs: {"enable_thinking": false}`
- Session: `soak_drive.py` through an `llmp proxy` (full mode), a looping
  driver of realistic agent traffic recorded 2026-12-27 over 1h17m
  (906 requests); this directory keeps a 191-request subset of whole
  sessions, redacted with `redact.py`. The full recording is not in the
  repository.

What the subset shows (three concurrent agents through one proxy):

- `soak-agent-alpha/1`: sessions where the date at the end of the system
  prompt changes before every turn (23 `system_changed` breaks over 54
  links, tail-only), plus a title side-call.
- `soak-agent-beta/1` and `soak-agent-gamma/1`: mostly clean sessions
  (cache hits), each with two single ISO-date changes whose trailing
  digits differ (`...12-26` -> `...12-27`), title side-calls, and one
  window where all three agents overlap (peak 2 concurrent requests).
- Mixed prompt lengths (250-5000 characters), tool subsets, streamed and
  non-streamed requests, 5-90 s gaps between sessions.

Verified against this recording: `stabilize_prompt_tail` and
`volatile_prompt_content` (weekday and ISO-date patterns) fire, tool-removal
and system-prompt-size suggestions price from real server counters
(`timings.cache_n` / `prompt_n` / `prompt_ms`), the side-call finding
fires, and `usage-summary` reports ctx vs ctx-need percentiles and peak
parallel conversations / concurrent requests above one. On the full
recording every loss-based estimate bracketed its measured loss
(low end equal to the measured loss, high end 0-2% above).

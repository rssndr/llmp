# Fixtures

Real recordings made with `llmp proxy`, one directory per server. Each
`*.jsonl` has a golden `*.report.json` next to it: `tests/fixtures.rs`
checks that `analyze` still gives exactly that report, and runs the
invariants of `docs/design.md` (section 10) over every recording.

When a change to the analysis changes a report on purpose, regenerate
the golden files and explain the change in the commit:

```
LLMP_UPDATE_GOLDEN=1 cargo test --test fixtures
```

## Making a recording

1. Start the server, and `llmp proxy --upstream HOST:PORT --listen 127.0.0.1:18090 --out session.jsonl`
   in front of it.
2. Run the scripted session through the proxy:
   `python3 drive.py --url http://127.0.0.1:18090 --api openai|ollama --model NAME`.
3. Stop the proxy with Ctrl+C.
4. Redact: `python3 redact.py session.jsonl` replaces home directories
   with `/home/user/` and drops any `authorization` or `cookie` field.
5. Write the golden report (above), and a `README.md` in the directory.

`drive.py` plays one agent session:

- a long system prompt with the date, and three tools
- five turns, streamed and non-streamed, with the tool results sent back
  when the model calls a tool
- a title side-call (no tools, 12 tokens) after turn 2
- the date in the system prompt changes before turn 4
- the last turn repeated streamed, to compare stream and non-stream
- a non-chat request (`/v1/models` or `/api/tags`) and a request for an
  unknown model

Temperature 0 and seed 1, so the stream and its non-streamed twin give
the same completion.

To play several agents at once, run several drivers in parallel through
the same proxy. `--user-agent`, `--tools` (a comma-separated subset of
`read_file,list_dir,write_file,search_code,run_tests`), `--role` (put
into the system prompt) and `--script turns` (five turns only) make each
one a different agent.

## Servers

| Directory | Server | API | Verified |
|---|---|---|---|
| `llama.cpp` | llama.cpp b10015 | `/v1/chat/completions` | yes, full and digest mode, and four parallel agents |
| `llama.cpp-live` | llama.cpp b10015 | `/v1/chat/completions` | yes, two live-driven agents, full and digest mode |
| `llama.cpp-soak` | llama.cpp 1.1.1-dev (a4e5552db) | `/v1/chat/completions` | yes, 35B MoE soak, three agents, full mode |
| `ollama` | Ollama 0.32.14 | `/api/chat` | yes |
| `ollama-openai` | Ollama 0.32.14 | `/v1/chat/completions` | yes |
| — | vLLM | `/v1/chat/completions` | no: not installed on the maintainer's machine |
| — | LM Studio | `/v1/chat/completions` | no: not installed on the maintainer's machine |

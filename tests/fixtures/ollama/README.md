# Ollama, native API

- Server: Ollama 0.32.14, `ollama serve`, model imported with
  `ollama create llmp-gemma` from `gemma-4-E2B-it-qat-UD-Q4_K_XL.gguf`
- Session: `drive.py --api ollama --model llmp-gemma` (`think: false`)

What it shows:

- `prompt_eval_count` is the whole prompt, even when the prompt was
  cached: two identical requests both reported 459, while
  `prompt_eval_duration` fell from 125 ms to 22 ms. So it is
  `prompt_tokens`, and Ollama reports neither reused nor evaluated
  tokens. Prefill time is known, but no loss can be measured.
- The unknown model answers 404 and is counted as `non_2xx`.

# Deepening llmp — design notes

Design notes for the next llmp iteration. **Implementation in progress
(started 2026-12-26).** Companions: `design.md` (current architecture),
`format.md` (record format). Interface with the bench side: see "Interface"
below.

Revised 2026-12-26 after an external review: detection/evidence made
concrete, the probe demoted to estimator validation, the doctor-vs-§7
contradiction resolved, format sharing replaced by shared conventions.

## Decisions closed (2026-12-26)

- **Window rule: row-level by `t_start_ms`.** Each row counts in the
  calendar window containing its start; a session spanning a boundary
  contributes rows to each window it touches. Partial edge windows are
  flagged. (design.md §11.)
- **Probe: skipped this iteration.** Revisit after phases 1–2 are
  validated against real recordings.
- **`llmp usage-summary` is built now**, alongside phase 1.
- **Suggestion wording never quotes message text** — phrased from
  positions and hashes only, so digest and full mode produce identical
  doctor output.
- **Savings range = own/bulk rate min/max** (design.md §12); no new
  statistics.
- **Non-additivity:** every counterfactual saving is labelled
  `additive: false` (upper bound); the host caps summed savings at the
  measured total loss. A true joint counterfactual is deferred.
- **Findings thresholds moved into `Config::Thresholds`** (defaults
  unchanged) — the static severity rules become tunable data; `llmp
  doctor` ranks by quantified savings instead of severity.

## What llmp is (and isn't)

Passive observation of real usage: a proxy between client and server that
records actual sessions and attributes lost prefill per cause, in
milliseconds. It answers "how well does my real setup use the model?"

Not: a speed benchmark, an engine launcher, a flag sweeper, a quality
harness. Those live on the bench side (`~/projects/bench/`).

One deliberate exception, kept small: estimator-validation probes
(below) talk to an *already-running* server with synthetic requests to
calibrate the rate model. They never launch engines or sweep flags, are
opt-in, and are recorded as calibration data.

## Current state

- Proxy + recorder (JSONL, `--digest` privacy mode) — solid.
- Analysis engine (`table.rs`: sessions, side-calls, prefix, reuse, loss,
  cause) — solid, and the foundation counterfactuals build on. **Not a
  replacement target.**
- `findings.rs` — severity rules now read their thresholds from
  `Config::Thresholds` (defaults unchanged), so they are tunable data.
  `analyze` still presents them in the old severity order; the
  deepening lives in `llmp doctor`, which ranks by quantified savings.
  This is the agreed compromise on "replace, don't extend": the static
  rules were made configurable, not deleted, and the random feel is
  addressed in doctor's output rather than in analyze's.
- Built (2026-12-26): windowed aggregation (`--windows`,
  `report.windows`), the suggestion engine (`report.suggestions`, seven
  classes, design.md §12), `llmp doctor`, `llmp usage-summary`
  (design.md §13). Validated end-to-end against a real llama-server
  recording, full and digest mode (tests/fixtures/llama.cpp-live).
- `design.md` §6.5 already prices a re-evaluated token:
  `lost_ms = lost × min(own rate, bulk rate)`.

## 1. Windowed aggregation (pure analysis — do first)

- Rollups over a time window (e.g. week/month), per model/client, built on
  the existing loss rows. No new estimation.
- Always pair totals with a share: `lost_ms` grows with usage and is not
  comparable across windows. Report `lost_ms / total prefill_ms` ("Across
  43 sessions this month: 2.1 h of 7.4 h prefill lost to system-prompt
  drift — 28%").
- Edge bias: sessions that span a window boundary. Define the window by
  session start (or count the whole session once); state the rule.
- Testable against the existing fixtures; delivers the aggregate sentence
  fastest.

## 2. Analytic counterfactuals (the suggestion layer)

**Suggestion classes are the spec work; the arithmetic is easy.** A hash
change tells you the system message changed, not *why*, and finding the
date in it needs text. Enumerate the classes first, each with the
evidence it needs and whether digest mode can compute it:

| Class | Evidence needed | Digest-computable? |
|---|---|---|
| tail-of-prompt instability (`tail` hash changes, `head` stable) | message digests (hashes, chars) | yes — "stabilize the end of your system prompt" |
| whole-message drift (system prompt rewritten) | message hashes + chars, prefix/suffix share | partially — chars yes, the text only in full mode |
| "a date/time in the prompt" diagnosis | text | full mode only (digest keeps 256-char head/tail hashes) |
| unused / oversized tool schemas | tool digests (already recorded) | yes (already a finding) |
| side-call on the conversation model | request linkage | yes (already a finding) |

Digest-mode limit, stated up front: full and digest recordings can differ
in client-loss size *and only there* (`design.md` §6.3); counterfactuals
widen that gap. List which classes digest mode can produce; the rest
require full mode.

- **Reuse §6.5's rate machinery.** Counterfactuals are arithmetic over
  the same per-domain rates (`own` / `bulk`, the `min` rule) — not a
  fresh "tokens × constant" formula. Carry a **range**, not a point
  estimate: prefill cost is not linear (fixed per-request overhead,
  batch effects).
- **Non-additivity must be handled explicitly.** Fixing the system-prompt
  drift and moving side-calls off the model recover overlapping prefill.
  A ranked list whose savings sum past the total measured loss destroys
  trust. Mitigations: compute a **joint counterfactual** ("all fixes
  applied") alongside per-suggestion ones, and/or label each suggestion's
  saving a **non-additive upper bound**. Note that observed `by_cause` is
  a different quantity (where the loss went) from a counterfactual (what
  a changed session would have cost) — do not read one off the other.
- Values are `Measured{value, source}` with `source: "estimate"` for
  analytic results (never a new parallel "confidence" field); reuse the
  existing finding confidence rule (`design.md` §7: rows with measured
  loss) alongside source.

## 3. Estimator validation (probe — last, opt-in)

- The probe is **validation/calibration of the rate model, not
  per-suggestion measurement**. Analytic counterfactuals stay the
  default; occasional probes verify the estimator (rate linearity across
  token counts, fixed overhead) and are stored as calibration data with
  `source: "measured"`. `analyze` stays a pure function of records.
- If kept, import the protocol proven on the moe-picker side: interleaved
  A-B-A-B ordering (a probe perturbs the cache it measures — back-to-back
  A/B has order effects), warm-up discard, median-of-N. On a one-slot
  server any probe evicts the conversation cache — opt-in, when asked.
- Open question: whether the probe lives in llmp or on the bench side
  (engine-comparison already measures prefill rates). Default: skip it in
  v1; decide before building.

## Output: `llmp doctor`

- Ranked list: finding → suggested change → estimated ms/tokens saved per
  session (range; upper bound, non-additive) → source (estimate/measured)
  + confidence.
- **Advice lives in the host.** `design.md` §7: "Findings are typed data
  for the host to rank, word and act on; llmp gives no advice." Resolution:
  the library and report types stay advice-free; `llmp doctor` is the
  shipped host CLI that words the suggestions from the same typed data
  (`design.md` §7 now says so).
- Additive within v1: `format.md` ignores unknown fields within the same
  major version, so a `suggestions[]` array on the report needs no format
  bump. Keep the typed `findings[]` API for hosts; `suggestions[]` is the
  doctor layer's input.
- **Replace, don't extend.** The target is `findings.rs`'s static severity
  rules — not `table.rs`, the prefix/reuse/loss engine the counterfactuals
  are built on.

## Cautions

- Measured-vs-estimated labeling is non-negotiable; unlabeled estimates
  become cargo cult.
- Counterfactual savings can exceed the measured loss of a session only
  through overlap; the non-additive / joint treatment above is the
  guardrail.

## Interface (contract with the bench side)

llmp is the *passive observation* project. `~/projects/bench/moe-picker/`
is the *active probing* project (the picker's side of the contract is in
`~/projects/bench/moe-picker/docs/NOTES.md`). Hand-offs:

1. **Objective inputs (picker v3) — a derived artifact, not report
   parsing.** `llmp usage-summary --json` → versioned
   `{model, ctx_percentiles {p50,p90,p99,max}, ctx_need_percentiles,
   prefill_share, decode_share, peak_parallel_conversations,
   peak_concurrent_requests}` — **built**; the picker side (consuming
   it) is still pending. The picker needs: context target (`ctx_need`,
   prompt plus output), objective weights (prefill/decode share), slot
   count (`peak_concurrent_requests` for `-np`; `peak_parallel_
   conversations` is cache warmth, not concurrency). Stable contract;
   the picker's "works without it" fallback stays intact.
2. **Shared conventions, not a shared format.** Full recordings contain
   user content; bench results do not — different privacy profiles.
   Share the envelope conventions `format.md` already documents:
   versioned JSONL, `Measured{value, source}`, null-means-not-measured,
   canonical hashing. The picker points at `format.md`; a common `kind`
   discriminator only if one history file is ever wanted.

## Sequencing

1. **Windowed aggregation + `llmp doctor` over existing loss data** —
   **built (2026-12-26)**: `Config.windows` / `--windows day|week|month`
   (design.md §11), `report.windows`, `report.suggestions`, the `llmp
   doctor` and `llmp usage-summary` commands, and the suggestion engine
   (design.md §12) with all seven classes. Findings thresholds moved
   into `Config::Thresholds`. Verified: fmt, clippy `-D warnings` on all
   three feature sets, 200 tests, goldens regenerated (purely additive:
   `windows`, `suggestions`, `schema_tokens` in `unused_tool`
   evidence).
2. **Analytic counterfactuals** — **built** with phase 1 (the seven
   classes in design.md §12, priced with §6.5 rates as estimate
   ranges); digest-mode limits as specified.
3. **Probe-based estimator validation** — **skipped** (decision
   2026-12-26); revisit after real-recording validation.

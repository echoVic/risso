# Unreleased

Safety and research follow-ups after v0.6.5.

## Changes

- **Cache hits from OpenAI-compatible endpoints.** Risso now reads prompt cache hits from `usage.prompt_tokens_details.cached_tokens`, which vLLM, API gateways and OpenAI send, when DeepSeek's `prompt_cache_hit_tokens` is absent. Before, a custom `base_url` always reported 0 cache-hit tokens, so cost estimates and `--max-cost-usd` priced every input token as a cache miss. This applies to streamed and non-streamed replies. An endpoint that reports neither field still counts 0 cache hits.
- **Context window per model.** `[models."<name>"]` now accepts `context_window` and `max_output_tokens`. For the model a request goes to, Risso uses that model's values first, then `[model_runtime]`, then the built-in defaults (a 1,000,000-token window and a reply reservation set by the reasoning effort). The window follows the model after `/model`, for `auto` (which uses `deepseek-flash`'s table), and for a subagent on another model, so a 128K custom model used next to DeepSeek no longer needs the global setting changed on every switch. `context_window` must be at least 32768 and `max_output_tokens` from 16384 to 384000; another value is a config error. A trusted project's `.risso/config.toml` can set both, as it can set `[model_runtime]`.
- **Reasoning effort per child agent.** The `subagent` tool takes `reasoning_effort` (`low`, `high` or `max`), and a custom agent file can set `reasoning_effort:` in its front matter, next to `model:`. The call wins over the agent file, and the agent file over the parent. When neither sets it, the child uses the parent's effort as before. A fork still uses the parent's effort. A resumed custom agent keeps an effort that its file or first call set.
- **Tokens and cost per solved task in eval summaries.** `scripts/eval/summarize.py` now keeps each trial's input, output and cache tokens and cost, and adds `tokens_per_solved_task` and `cost_per_solved_task` (USD) to the totals next to the pass rate. They divide what every trial spent by the passed trials, and are `null` when nothing passed.

## Compatibility

- With an OpenAI-compatible `base_url` that reports `prompt_tokens_details.cached_tokens`, the cache-hit count in `/cost`, `/status` and `usage.updated` events is no longer 0, and cost estimates are lower.
- A `[models."<name>"]` table with `context_window` below 32768, or `max_output_tokens` outside 16384 to 384000, now makes Risso leave out that config file with a warning. Before, both keys were ignored.
- The `subagent` tool schema has a new optional `reasoning_effort` field. A custom agent file with `reasoning_effort:` was rejected before; an invalid value is still rejected.
- Summaries from `scripts/eval/summarize.py` gain per-trial `input_tokens`, `output_tokens`, `cache_tokens` and `cost_usd_micros`, and the two totals above. Existing keys are unchanged, so `schema_version` stays 1.

## Verification

Each change started from tests that failed first. The provider tests parse streamed and non-streamed usage with DeepSeek's cache field, the OpenAI field, both, and neither. The config tests read, reject and layer the new `[models."<name>"]` keys, and runtime tests check the window at turn setup, in the context meter after a model switch, and in a child on another model. The subagent tests check the effort read from the tool call and from agent files, the frozen custom-agent definition, and the effort a child runs at on the sync, hosted and detached paths. The eval tests build Harbor run directories with solved, failed and unrecorded trials. On Linux, the orca-core, orca-provider, orca-tools and orca-runtime libraries and their integration tests, `cli_contracts`, clippy and the four boundary validators ran; every failure left also fails at v0.6.5 on the same machine. macOS and Windows were not run.

# Unreleased

Safety and research follow-ups after v0.6.5.

## Changes

- **Cache hits from OpenAI-compatible endpoints.** Risso now reads prompt cache hits from `usage.prompt_tokens_details.cached_tokens`, which vLLM, API gateways and OpenAI send, when DeepSeek's `prompt_cache_hit_tokens` is absent. Before, a custom `base_url` always reported 0 cache-hit tokens, so cost estimates and `--max-cost-usd` priced every input token as a cache miss. This applies to streamed and non-streamed replies. An endpoint that reports neither field still counts 0 cache hits.
- **Context window per model.** `[models."<name>"]` now accepts `context_window` and `max_output_tokens`. For the model a request goes to, Risso uses that model's values first, then `[model_runtime]`, then the built-in defaults (a 1,000,000-token window and a reply reservation set by the reasoning effort). The window follows the model after `/model`, for `auto` (which uses `deepseek-flash`'s table), and for a subagent on another model, so a 128K custom model used next to DeepSeek no longer needs the global setting changed on every switch. `context_window` must be at least 32768 and `max_output_tokens` from 16384 to 384000; another value is a config error. A trusted project's `.risso/config.toml` can set both, as it can set `[model_runtime]`.

## Compatibility

- With an OpenAI-compatible `base_url` that reports `prompt_tokens_details.cached_tokens`, the cache-hit count in `/cost`, `/status` and `usage.updated` events is no longer 0, and cost estimates are lower.
- A `[models."<name>"]` table with `context_window` below 32768, or `max_output_tokens` outside 16384 to 384000, now makes Risso leave out that config file with a warning. Before, both keys were ignored.

## Verification

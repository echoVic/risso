# Unreleased

Safety and research follow-ups after v0.6.5.

## Changes

- **Cache hits from OpenAI-compatible endpoints.** Risso now reads prompt cache hits from `usage.prompt_tokens_details.cached_tokens`, which vLLM, API gateways and OpenAI send, when DeepSeek's `prompt_cache_hit_tokens` is absent. Before, a custom `base_url` always reported 0 cache-hit tokens, so cost estimates and `--max-cost-usd` priced every input token as a cache miss. This applies to streamed and non-streamed replies. An endpoint that reports neither field still counts 0 cache hits.

## Compatibility

- With an OpenAI-compatible `base_url` that reports `prompt_tokens_details.cached_tokens`, the cache-hit count in `/cost`, `/status` and `usage.updated` events is no longer 0, and cost estimates are lower.

## Verification

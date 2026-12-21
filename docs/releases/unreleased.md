# Unreleased

Follow-ups to v0.6.5 on safety and research tasks.

## Changes

- **Network reads run in parallel under a budget when the batch fits.** With `--max-tool-calls`, `--max-cost-usd` or another limit set, as in scheduled runs and `risso exec`, `web_search`, `web_fetch` and `read_document` calls in one model reply ran one at a time. Now they run together, up to `tools.max_read_parallel`, when the whole batch fits in what is left of the budget: one tool call for each call, and under a cost cap the most DeepSeek can bill each call ($0.75 per 1,000 searches or fetches). That cost is held from the budget until the fees are charged, and what the batch did not spend is released after it. A batch that does not fit is shortened to the calls that fit; a single call runs on its own, as before. Under a cost cap, `read_document` still runs one at a time, because its OCR fee depends on the page count. Results, events and budget accounting are the same as running the calls one by one. With no budget set, nothing changes.

## Compatibility

- Under a budget, consecutive network reads in one reply can now run at the same time, and their requests reach servers in any order. A limit on turns or wall time alone no longer makes them run one at a time. Results are still recorded in the model's request order, and a batch never starts a call that the same calls run one by one would not start.

## Verification

- Network reads under a budget: new scheduler tests show a batch that fits the remaining tool calls runs in parallel, one with room for two of four runs two together and then one at a time, a cost cap that covers the fees runs the batch in parallel and one that does not shortens it, and OCR reads stay sequential under a cost cap. Runtime tests against a local server show four 400 ms `web_fetch` calls under a 10-call budget finishing in about 0.40 s instead of 1.50 s, the call past a 3-call budget never starting, and a parallel batch leaving the same results, journal, fees and events as the same fetches run one by one.

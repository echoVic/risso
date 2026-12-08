import assert from "node:assert/strict";
import test from "node:test";
import { checkDocsLinks } from "./check-docs-links.mjs";

const routes = [{ id: "quickstart", file: "quickstart" }, { id: "overview", file: "overview" }];
const inspect = (source) => checkDocsLinks(routes, [
  ["quickstart.mdx", "## **Getting** `started`\n\n## Getting started"],
  ["overview.mdx", source],
]);

for (const [source, url] of [
  ['[a](quickstart.md "t")', 'quickstart.md'],
  ['[a][ref]\n\n[ref]: quickstart.md', 'quickstart.md'],
  ['[a](/docs#no-such-page)', '/docs#no-such-page'],
  ['[a](./quickstart)', './quickstart'],
  ['[a](http://rissoagent.dev/docs/#no-such-page)', 'http://rissoagent.dev/docs/#no-such-page'],
  ['[a](https://rissoagent.dev/docs/#no-such-page)', 'https://rissoagent.dev/docs/#no-such-page'],
  ['<a href="#quickstart/missing">text</a>', '#quickstart/missing'],
  ['[a](#quickstart/%ff)', '#quickstart/%ff'],
]) {
  test(`rejects unresolved ${url}`, () => {
    assert.deepEqual(inspect(source).failures, [`overview.mdx: unresolved documentation link ${url}`]);
  });
}

test("uses rendered heading IDs and accepts valid docs URLs", () => {
  const result = inspect('[a](#quickstart/getting-started) [b](/docs#quickstart/getting-started-1) [c](https://rissoagent.dev/docs/#quickstart) [d](https://example.com/docs/#other)');
  assert.deepEqual(result, { checked: 3, failures: [] });
});

import assert from "node:assert/strict";
import test from "node:test";
import { mkdtempSync, rmSync, symlinkSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import os from "node:os";
import path from "node:path";
import { checkDocsLinks, homepageDocsLinks } from "./check-docs-links.mjs";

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

test("checks the www docs hostname", () => {
  assert.deepEqual(inspect('[a](https://www.rissoagent.dev/docs/#quickstart/getting-started)'), { checked: 1, failures: [] });
  assert.equal(inspect('[a](https://www.rissoagent.dev/docs/#missing)').failures.length, 1);
});

test("the CLI runs through a symlink", () => {
  const directory = mkdtempSync(path.join(os.tmpdir(), "risso-links-"));
  try {
    const entry = path.join(directory, "check.mjs");
    symlinkSync(fileURLToPath(new URL("./check-docs-links.mjs", import.meta.url)), entry);
    const result = spawnSync(process.execPath, [entry], { encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /Documentation links verified: [1-9]/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("validates homepage docs links including template hrefs", () => {
  const links = homepageDocsLinks('const copy = { href: "/docs/#quickstart/getting-started" }; <a href={`${links.docs}#missing`}>Migrate</a>');
  assert.deepEqual(links, ["/docs/#quickstart/getting-started", "/docs/#missing"]);
  const result = checkDocsLinks(routes, [["quickstart.mdx", "## Getting started"], ["overview.mdx", ""]], links);
  assert.deepEqual(result, { checked: 1, failures: ["App.tsx: unresolved documentation link /docs/#missing"] });
});

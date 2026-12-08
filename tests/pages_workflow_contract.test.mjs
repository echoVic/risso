import { readFileSync } from "node:fs";
import test from "node:test";
import assert from "node:assert/strict";

const workflow = readFileSync(".github/workflows/pages.yml", "utf8");

test("Pages workflow uses Node 24 compatible GitHub actions", () => {
  const expectedActions = [
    "actions/checkout@v7",
    "actions/setup-node@v6",
    "actions/configure-pages@v6",
    "actions/upload-pages-artifact@v5",
    "actions/deploy-pages@v5",
  ];

  for (const action of expectedActions) {
    assert.match(workflow, new RegExp(`uses:\\s+${action.replace("/", "\\/")}`));
  }

  assert.match(workflow, /node-version:\s+24/);
});

test("Pages deployment retries the transient GitHub Pages failure once", () => {
  assert.match(workflow, /id:\s+deployment[\s\S]*?continue-on-error:\s+true/);
  assert.match(workflow, /id:\s+deployment_retry/);
  assert.match(workflow, /if:\s+\$\{\{\s*steps\.deployment\.outcome == 'failure'\s*\}\}/);
  assert.match(
    workflow,
    /url:\s+\$\{\{\s*steps\.deployment\.outputs\.page_url \|\| steps\.deployment_retry\.outputs\.page_url\s*\}\}/,
  );
});

test("Pages validates SEO and docs links before uploading the build", () => {
  assert.match(workflow, /run: npm run build[\s\S]*?run: npm run check:seo[\s\S]*?uses: actions\/upload-pages-artifact@/);
});

test("site pull requests run the build, SEO checks and link fixtures", () => {
  const site = readFileSync(".github/workflows/site-check.yml", "utf8");
  const pullRequest = site.match(/^  pull_request:\n([\s\S]*?)(?=^\S)/m)?.[1];
  assert.ok(pullRequest, "site check must run on pull_request");
  assert.match(pullRequest, /paths:\n(?:[^\n]*\n)*?\s+- ['"]site\/\*\*['"]/);
  assert.match(pullRequest, /- ['"]\.github\/workflows\/site-check\.yml['"]/);
  assert.match(site, /working-directory: site/);
  assert.match(site, /run: npm run build[\s\S]*?run: npm run check:seo[\s\S]*?run: node --test scripts\/check-docs-links\.test\.mjs/);
});

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

for (const [leg, positional] of [
  ["acp-daemon", true],
  ["acp-surface", false],
  ["custom-agent", true],
  ["server-approval-recovery", false],
  ["tui-approval-recovery", false],
]) {
  test(`${leg} starts with the DeepSeek fixture key and a configured temp home`, { skip: process.platform === "win32" }, (t) => {
    const root = mkdtempSync(path.join(tmpdir(), "risso-release-env-"));
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const account = path.join(root, "account");
    mkdirSync(account);
    const binary = path.join(root, "stub.mjs");
    const evidence = path.join(root, "child.json");
    const fixture = "offline-release-check";
    writeFileSync(binary, `#!/usr/bin/env node
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
const env = process.env;
assert.equal(env.HOME, ${JSON.stringify(account)});
assert.ok(env.RISSO_HOME);
assert.equal(env.RISSO_HOME, env.ORCA_HOME);
assert.equal(env.RISSO_API_KEY, ${JSON.stringify(fixture)});
assert.equal(env.ORCA_API_KEY, ${JSON.stringify(fixture)});
for (const name of Object.keys(env)) {
  if (["RISSO_HOME", "ORCA_HOME", "RISSO_API_KEY", "ORCA_API_KEY"].includes(name)) continue;
  assert.doesNotMatch(name, /^(RISSO_|ORCA_|DEEPSEEK_)/i);
}
const config = readFileSync(path.join(env.RISSO_HOME, "config.toml"), "utf8");
writeFileSync(${JSON.stringify(evidence)}, JSON.stringify({ home: env.RISSO_HOME, config }));
process.exit(42);
`, { mode: 0o700 });
    const harness = fileURLToPath(new URL(`./real-api-${leg}.mjs`, import.meta.url));
    const result = spawnSync(process.execPath, [harness, ...(positional ? [binary] : ["--bin", binary, "--timeout-ms", "5000"])], {
      env: { HOME: account, TMPDIR: root, PATH: process.env.PATH, DEEPSEEK_API_KEY: fixture,
        ORCA_MODE: "plan", ORCA_STRICT_TOOLS: "1", ORCA_SHELL: "/unused",
        RISSO_MODE: "plan", RISSO_STRICT_TOOLS: "1", RISSO_SHELL: "/unused" },
      encoding: "utf8",
      timeout: 15000,
    });
    assert.ifError(result.error);
    const output = `${result.stdout}${result.stderr}`;
    assert.equal(result.status, 1, output);
    assert.ok(existsSync(evidence), `fixture child did not record its environment\n${output}`);
    const { home, config } = JSON.parse(readFileSync(evidence, "utf8"));
    const serverSettings = 'mode = "suggest"\n[[permissions.rules]]\ntool = "write_file"\npattern = "**"\ndecision = "allow"\n';
    assert.equal(config, "update_check = false\nauto_memory = false\n" + (leg === "server-approval-recovery" ? serverSettings : ""));
    assert.equal(existsSync(home), false, "harness must remove its temp home after the stub exits");
  });
}

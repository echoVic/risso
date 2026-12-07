import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { sourceHome } from "../scripts/release/source-home.mjs";

function exercise(t, resolve) {
  const account = mkdtempSync(path.join(tmpdir(), "risso-home-port-"));
  t.after(() => rmSync(account, { recursive: true, force: true }));
  const legacy = path.join(account, ".orca");
  const current = path.join(account, ".risso");
  assert.equal(resolve(account, {}), current);
  mkdirSync(legacy);
  mkdirSync(current);
  writeFileSync(path.join(current, "config.toml"), "# stray");
  assert.equal(resolve(account, {}), legacy);
  assert.equal(resolve(account, { RISSO_HOME: "  ", ORCA_HOME: "/unused" }), legacy);
  assert.equal(resolve(account, { ORCA_HOME: "/explicit" }), "/explicit");
  for (const name of [".risso-home", "migrated-from-orca.json"]) {
    const marker = path.join(current, name);
    writeFileSync(marker, "");
    assert.equal(resolve(account, {}), current);
    rmSync(marker);
  }
  rmSync(current, { recursive: true, force: true });
  const external = path.join(account, "external");
  mkdirSync(external);
  mkdirSync(current);
  rmSync(legacy, { recursive: true, force: true });
  symlinkSync(external, legacy);
  assert.equal(resolve(account, {}), legacy);
  rmSync(legacy);
  symlinkSync(".risso", legacy);
  assert.equal(resolve(account, {}), current);
}

test("release credential lookup respects the home markers", (t) => exercise(t, sourceHome));

test("LIVE TUI home pin respects the home markers", { skip: process.platform === "win32" }, (t) => {
  const script = readFileSync(new URL("./tui-e2e/orca-extended.sh", import.meta.url), "utf8");
  const implementation = script.match(/^resolve_live_home\(\) \{[\s\S]*?^\}/m)?.[0];
  assert.ok(implementation);
  exercise(t, (account, env) => execFileSync("/bin/bash", ["--norc", "-c", `${implementation}\nresolve_live_home "$1"`, "bash", account], { env: { HOME: account, ...env }, encoding: "utf8" }).trimEnd());
});

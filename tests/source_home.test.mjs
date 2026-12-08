import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { sourceHome, sourceApiKey, withoutProviderSettings, withoutRissoSettings } from "../scripts/release/source-home.mjs";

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


test("release API keys prefer Risso, then Orca, then the marked home", (t) => {
  const account = mkdtempSync(path.join(tmpdir(), "risso-key-port-"));
  t.after(() => rmSync(account, { recursive: true, force: true }));
  for (const name of [".orca", ".risso"]) {
    const home = path.join(account, name);
    mkdirSync(home);
    writeFileSync(path.join(home, "auth.json"), JSON.stringify({ DEEPSEEK_API_KEY: `file:${name}` }));
  }
  assert.equal(sourceApiKey({ RISSO_API_KEY: "fixture-risso", ORCA_API_KEY: "fixture-orca" }, account), "fixture-risso");
  assert.equal(sourceApiKey({ RISSO_API_KEY: " ", ORCA_API_KEY: "fixture-orca" }, account), "fixture-orca");
  assert.equal(sourceApiKey({ DEEPSEEK_API_KEY: "fixture-provider" }, account), "fixture-provider");
  assert.equal(sourceApiKey({}, account), "file:.orca");
  writeFileSync(path.join(account, ".risso", ".risso-home"), "");
  assert.equal(sourceApiKey({}, account), "file:.risso");
});

test("child environments exclude host Risso overrides and keep explicit harness controls", () => {
  const env = { RISSO_API_KEY: "host-key", RISSO_BASE_URL: "http://host.invalid", RISSO_MODEL: "host-model",
    RISSO_HOME: "/host/home", RISSO_FUTURE_SETTING: "host", NODE_OPTIONS: "--inspect",
    ORCA_RELEASE_FAKE_SCENARIO: "fixture", PATH: "/fixture/bin" };
  assert.deepEqual(withoutRissoSettings(env), { ORCA_RELEASE_FAKE_SCENARIO: "fixture", PATH: "/fixture/bin" });
  assert.equal(env.RISSO_API_KEY, "host-key");
});

test("release children retain only named fixture switches under product prefixes", () => {
  const settings = Object.fromEntries(["RISSO", "ORCA", "DEEPSEEK"].flatMap((prefix) =>
    ["API_KEY", "BASE_URL", "MODEL", "REASONING_EFFORT", "MODE", "STRICT_TOOLS", "SHELL", "PRICING_URL", "SUMMARY_DEBUG"].map((suffix) => [`${prefix}_${suffix}`, "host-fixture"]),
  ));
  const controls = {
    PATH: "/fixture/bin",
    ORCA_FAKE_BAD_CLI: "1",
    ORCA_FAKE_GOAL_PAUSE_REASON: "fixture",
    ORCA_FAKE_GOAL_REJECTED_PERSISTED_INTENTS: "1",
    ORCA_RELEASE_FAKE_SCENARIO: "fixture",
    ORCA_RELEASE_FAKE_LOG: "/fixture/log",
    ORCA_FIXTURE_VERSION_BRAND: "orca",
  };
  const env = { ...settings, ...controls, RISSO_HOME: "/fixture/source", ORCA_HOME: "/fixture/legacy",
    ORCA_FAKE_UNRECOGNIZED: "host-fixture", ORCA_ACCEPTANCE_KEEP: "1", Orca_Mode: "host-fixture" };
  assert.deepEqual(withoutProviderSettings(env), controls);
  assert.equal(sourceApiKey(env, "/unused"), "host-fixture");
});

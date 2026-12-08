#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const repoRoot = path.resolve(import.meta.dirname, "..", "..");
const script = path.join(repoRoot, "scripts", "release", "verify-version-sync.mjs");
const tempDir = mkdtempSync(path.join(os.tmpdir(), "orca-version-sync-test-"));

function write(relative, value) {
  const file = path.join(tempDir, relative);
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, value);
}

function invoke() {
  try {
    return { ok: true, output: execFileSync(process.execPath, [script, "--root", tempDir], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }) };
  } catch (error) { return { ok: false, output: `${error.stdout ?? ""}${error.stderr ?? ""}` }; }
}

try {
  write("Cargo.toml", '[package]\nversion = "1.2.3"\n');
  write("Cargo.lock", '[[package]]\nname = "orca-agent"\nversion = "1.2.3"\n');
  const pins = Object.fromEntries(
    ["darwin-arm64", "darwin-x64", "linux-arm64", "linux-x64", "win32-arm64", "win32-x64"].map(
      (platform) => [`@blade-ai/risso-${platform}`, `npm:@blade-ai/risso@1.2.3-${platform}`],
    ),
  );
  const writeRisso = () => write("npm/risso/package.json", JSON.stringify({ version: "1.2.3", optionalDependencies: pins }));
  writeRisso();
  write("npm/orca/package.json", '{"version":"1.2.3","dependencies":{"@blade-ai/risso":"1.2.3"}}\n');
  write("site/src/shared.ts", 'export const releaseVersion = "v1.2.3";\nconst releases = [{ version: "v1.2.3" }];\n');
  write("site/src/changelog/Changelog.tsx", 'const notes = { "v1.2.3": "ok" };\n');
  write("docs/releases/v1.2.3.md", "# Orca v1.2.3\n");
  const success = invoke();
  if (!success.ok || !success.output.includes("Version sync verified")) throw new Error(`version sync positive fixture failed: ${success.output}`);
  const alias = "@blade-ai/risso-linux-x64";
  const correctPin = pins[alias];
  for (const wrongPin of ["npm:@blade-ai/risso@1.2.2-linux-x64", undefined]) {
    pins[alias] = wrongPin;
    writeRisso();
    const drift = invoke();
    if (drift.ok || !drift.output.includes(alias)) throw new Error(`optional pin drift accepted: ${drift.output}`);
  }
  pins[alias] = correctPin;
  writeRisso();
  pins["@blade-ai/risso-unexpected"] = "npm:@blade-ai/risso@1.2.3-unexpected";
  writeRisso();
  const extra = invoke();
  if (extra.ok || !extra.output.includes("unexpected optional dependency @blade-ai/risso-unexpected")) {
    throw new Error(`unexpected optional dependency accepted: ${extra.output}`);
  }
  delete pins["@blade-ai/risso-unexpected"];
  writeRisso();
  const missingChecks = [];
  for (const [version, pin, label] of [
    ["1.2.2", "1.2.3", "npm/orca package"],
    ["1.2.3", "1.2.2", "npm/orca @blade-ai/risso pin"],
    ["1.2.3", "^1.2.3", "npm/orca @blade-ai/risso pin"],
  ]) {
    write("npm/orca/package.json", JSON.stringify({ version, dependencies: { "@blade-ai/risso": pin } }));
    const drift = invoke();
    if (drift.ok || !drift.output.includes(label)) missingChecks.push(`${label} accepted ${version} with pin ${pin}: ${drift.output.trim()}`);
  }
  if (missingChecks.length) throw new Error(missingChecks.join("\n"));
  console.log("verify-version-sync release checks ok");
} finally {
  rmSync(tempDir, { recursive: true, force: true });
}

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (file) => readFileSync(new URL(`../${file}`, import.meta.url), "utf8");

test("the PowerShell installer accepts every Windows updater argument", () => {
  const updater = read("crates/orca-runtime/src/update_check.rs");
  const start = updater.indexOf("fn windows_standalone_update_command(");
  assert.ok(start >= 0, "could not find the Windows standalone updater");
  const windowsUpdater = updater.slice(start).replace(/[ \t]*\\[ \t]*\r?\n[ \t]*/g, " ");
  const invocation = windowsUpdater.match(/-OutFile \$tmp; & \$tmp([^;]+);/);
  assert.ok(invocation, "could not find the updater command after & $tmp");
  const command = invocation[1].replace(/\{(\w+)\}/g, (_, name) => {
    const argument = windowsUpdater.match(new RegExp(`let ${name}\\s*=[\\s\\S]*?format!\\("([^"\\n]+)"`));
    assert.ok(argument, `could not find the updater argument ${name}`);
    return argument[1];
  });
  const parameters = [...command.matchAll(/\s-([\w]+)\b/g)].map(([, name]) => name);
  assert.ok(parameters.length > 0, "no updater parameter names were found");
  const paramBlock = read("install.ps1").match(/^param\(([\s\S]*?)^\)/m)?.[1];
  assert.ok(paramBlock, "could not find the installer param block");
  for (const name of parameters) {
    assert.match(paramBlock, new RegExp(`^\\s*\\[\\w+\\]\\$${name}\\b`, "im"), `missing -${name}`);
  }
});

// Actions exits with the last native status after invoking a PowerShell step.
test("the alias probe explicitly succeeds after its expected native failure", () => {
  const probe = read("tests/install-ps1-alias-probe.ps1");
  const success = /Write-Output [^\r\n]+\r?\n\s+exit 0\r?\n} finally/;
  assert.match(probe, success);
  assert.match(probe.replace(/\r?\n/g, "\r\n"), success);
});

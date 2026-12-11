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

test("PowerShell downloads suppress progress only in child scopes", () => {
  const installer = read("install.ps1");
  const requests = installer.match(/^[ \t]*Invoke-WebRequest\b/gm) ?? [];
  const scopedRequests = installer.match(/^[ \t]*& \{\r?\n[ \t]*\$ProgressPreference = "SilentlyContinue"\r?\n[ \t]*Invoke-WebRequest[^\r\n]+\r?\n[ \t]*\}/gm) ?? [];
  const assignments = installer.match(/^[ \t]*\$(?:\w+:)?ProgressPreference\s*=/gim) ?? [];
  assert.equal(requests.length, 3, "expected modern archive, legacy archive, and checksum requests");
  assert.equal(scopedRequests.length, requests.length, "every request must set silent progress in a child scope");
  assert.equal(assignments.length, scopedRequests.length, "no progress assignment may escape the download scopes");
});

test("the older Orca notice follows the version resolved from any orca path", () => {
  const installer = read("install.ps1");
  const probe = "$oldOrca = Get-Command orca -CommandType Application";
  const probeIndex = installer.lastIndexOf(probe);
  assert.notEqual(probeIndex, -1, "could not find the installer’s post-install orca version check");
  const close = installer.indexOf('Write-Host "Installed $installPath and native Windows helpers"', probeIndex);
  assert.notEqual(close, -1, "could not find the end of the post-install version check");
  const resolvedCommand = installer.slice(probeIndex, close);
  assert.match(resolvedCommand, /if \(\$oldOrca\)\s*\{/, "the notice check must run whenever Get-Command resolves orca");
  assert.match(resolvedCommand, /if \(\$oldVersion -cmatch '\^orca 0\\\.'\)\s*\{/, "the notice must be gated by the resolved older version");
  assert.doesNotMatch(resolvedCommand, /\$oldOrca\.Source\s+(?:-ne|-cne|-notmatch)/,
    "the alias-directory path must not suppress an older-Orca notice when the opt-out preserves it");
});

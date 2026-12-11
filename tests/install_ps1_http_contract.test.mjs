import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import os from "node:os";
import path from "node:path";
import test from "node:test";

const installScript = path.resolve(import.meta.dirname, "../install.ps1");
const requestedVersion = "v0.6.0";
const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");
const installTimeoutMs = 60_000;
const caseTimeoutMs = installTimeoutMs + 15_000;
const progressTimeoutMs = 180_000;

async function serveRelease(t, target, {
  modern, legacy, modernStatus = 200, legacyStatus = 200, badChecksum = false,
  repo = "echoVic/risso", releasePath = `download/${requestedVersion}`,
}) {
  const requests = [];
  const arrivals = [];
  const url = `/${repo}/releases/${releasePath}`;
  const modernName = `risso-${target}.zip`;
  const legacyName = `orca-${target}.zip`;
  const responses = new Map([
    [`${url}/${modernName}`, [modernStatus, modern]],
    [`${url}/${legacyName}`, [legacyStatus, legacy]],
    [`${url}/${modernName}.sha256`, [200, `${badChecksum ? "0".repeat(64) : digest(modern)}  ${modernName}\n`]],
    [`${url}/${legacyName}.sha256`, [200, `${digest(legacy)}  ${legacyName}\n`]],
  ]);
  const server = createServer((request, response) => {
    requests.push(request.url);
    const [status, body] = responses.get(request.url) ?? [404];
    arrivals.push({ url: request.url, status, at: performance.now() });
    response.writeHead(status, { "content-type": "application/octet-stream" });
    response.end(status === 200 ? body : `HTTP ${status}`);
  });
  server.listen(0, "127.0.0.1");
  t.after(() => {
    server.closeAllConnections();
    return new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  });
  await once(server, "listening");
  return { origin: `http://127.0.0.1:${server.address().port}`, requests, arrivals, url, modernName, legacyName };
}

function assertRequests(release, ...names) {
  assert.deepEqual(release.requests, names.map((name) => `${release.url}/${name}`),
    "installer must request only the expected archives and checksums in order");
}

test("the Windows installer HTTP fixture serves versioned archives, errors and SHA-256 sidecars", async (t) => {
  const modern = Buffer.from("modern bundle bytes");
  const legacy = Buffer.from("legacy bundle bytes");
  const target = "x86_64-pc-windows-msvc";
  for (const mode of [
    { modernStatus: 200, legacyStatus: 200 },
    { modernStatus: 404, legacyStatus: 200 },
    { modernStatus: 500, legacyStatus: 200 },
    { modernStatus: 404, legacyStatus: 404 },
    { modernStatus: 200, legacyStatus: 200, badChecksum: true, repo: "legacy/override", releasePath: "latest/download" },
  ]) {
    const release = await serveRelease(t, target, { modern, legacy, ...mode });
    const get = (name) => fetch(`${release.origin}${release.url}/${name}`);
    const names = [];
    for (const [name, status, bytes] of [
      [release.modernName, mode.modernStatus, modern], [release.legacyName, mode.legacyStatus, legacy],
    ]) {
      const response = await get(name);
      names.push(name);
      assert.equal(response.status, status, `${name} must return the scenario's HTTP status`);
      if (status !== 200) {
        await response.text();
        continue;
      }
      assert.deepEqual(Buffer.from(await response.arrayBuffer()), bytes, `${name} must serve the fixture bytes`);
      const sidecar = `${name}.sha256`;
      const checksum = await get(sidecar);
      names.push(sidecar);
      assert.equal(checksum.status, 200, `${name} must have a checksum sidecar`);
      const expected = mode.badChecksum && name === release.modernName ? "0".repeat(64) : digest(bytes);
      assert.equal(await checksum.text(), `${expected}  ${name}\n`, `${name} must serve the expected SHA-256`);
    }
    assertRequests(release, ...names);
  }
});

// Build native --version stubs with Windows PowerShell's in-box C# compiler.
// A second Risso version lets the reinstall check distinguish a refreshed alias.
const buildFixtures = String.raw`
$ErrorActionPreference = 'Stop'
function New-VersionExe([string]$Name, [string]$First, [string]$Second = '') {
    $code = @"
using System;
public static class Fixture$Name {
    public static int Main(string[] args) {
        if (args.Length != 1 || args[0] != "--version") return 1;
        Console.WriteLine("$First");
        if ("$Second".Length > 0) Console.WriteLine("$Second");
        return 0;
    }
}
"@
    Add-Type -TypeDefinition $code -OutputAssembly (Join-Path $PSScriptRoot "$Name.exe") -OutputType ConsoleApplication
}
function New-Bundle([string]$Name, [string]$Prefix, [string]$Exe) {
    $stage = Join-Path $PSScriptRoot $Name
    New-Item -ItemType Directory -Path $stage | Out-Null
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot "$Exe.exe") -Destination (Join-Path $stage "$Prefix.exe")
    foreach ($member in "$Prefix-windows-runner.exe", "$Prefix-windows-sandbox-setup.exe", 'LICENSE') {
        Set-Content -LiteralPath (Join-Path $stage $member) -Value 'fixture'
    }
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath (Join-Path $PSScriptRoot "$Name.zip")
}
New-VersionExe Risso 'risso 0.6.0'
New-VersionExe RissoNext 'risso 0.6.1'
New-VersionExe Orca 'orca 0.5.34'
New-VersionExe Pilion 'orca 0.4.31'
New-VersionExe Foreign 'Screen reader 46' 'orca 0.5.34'
New-Bundle modern risso Risso
New-Bundle refresh risso RissoNext
New-Bundle legacy orca Orca
`;

// Test-only URL hook, like the curl/wget wrappers in the shell contract.
// Rewrite only the origin. Pass the real HTTP response or exception to install.ps1.
const runFixture = String.raw`
$ErrorActionPreference = 'Stop'
function Write-Timeline([string]$Phase) {
    [Console]::Error.WriteLine(('TIMELINE {0} {1}' -f [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds(), $Phase))
}
Write-Timeline 'wrapper entered'
if ($PSVersionTable.PSVersion.Major -ne 5 -or $PSVersionTable.PSVersion.Minor -ne 1) {
    throw 'The installer contract requires Windows PowerShell 5.1'
}
function Invoke-WebRequest {
    param([switch]$UseBasicParsing, [uri]$Uri, [string]$OutFile)
    if ($Uri.Scheme -ne 'https' -or $Uri.Host -ne 'github.com') { throw "Unexpected download origin: $Uri" }
    Write-Timeline "request start $($Uri.PathAndQuery) progress=$ProgressPreference"
    try {
        Microsoft.PowerShell.Utility\Invoke-WebRequest -UseBasicParsing -Uri ($env:RISSO_TEST_SERVER + $Uri.PathAndQuery) -OutFile $OutFile
    } finally {
        Write-Timeline "request end $($Uri.PathAndQuery)"
    }
}
try {
    Write-Timeline "caller progress before $ProgressPreference local=$([bool](Get-Variable ProgressPreference -Scope Local -ErrorAction Ignore))"
    Write-Timeline 'installer start'
    # Dot-source to exercise caller scope, as with the README's Invoke-Expression command.
    . $env:RISSO_TEST_INSTALLER -NonInteractive
    exit $LASTEXITCODE
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
} finally {
    Write-Timeline 'installer end'
    Write-Timeline "caller progress after $ProgressPreference local=$([bool](Get-Variable ProgressPreference -Scope Local -ErrorAction Ignore))"
}
`;

const powershellArgs = ["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"];

const measureDownload = String.raw`
$ErrorActionPreference = 'Stop'
if ($env:RISSO_TEST_PROGRESS -eq 'silent') { $ProgressPreference = 'SilentlyContinue' }
$timer = [Diagnostics.Stopwatch]::StartNew()
Microsoft.PowerShell.Utility\Invoke-WebRequest -UseBasicParsing -Uri $env:RISSO_TEST_DOWNLOAD -OutFile $env:RISSO_TEST_DESTINATION
[Console]::WriteLine(('progress={0} elapsedMs={1}' -f $ProgressPreference, $timer.ElapsedMilliseconds))
`;

function runTimedProcess(t, executable, args, options, arrivals = []) {
  return new Promise((resolve, reject) => {
    const started = performance.now();
    const startedAt = Date.now();
    let processExit;
    const child = execFile(executable, args, options, (error, stdout, stderr) => {
      const exited = processExit ?? performance.now();
      const lastRequest = arrivals.at(-1);
      const timeline = /^TIMELINE (\d+) ([^\r\n]+)(?:\r?\n|$)/gm;
      const phases = Array.from(stderr.matchAll(timeline), ([, timestamp, phase]) => ({
        phase,
        atMs: Number(timestamp) - startedAt,
      }));
      t.diagnostic(JSON.stringify({
        elapsedMs: Math.round(exited - started),
        requests: arrivals.map(({ url, status, at }) => ({ url, status, atMs: Math.round(at - started) })),
        afterLastRequestMs: lastRequest ? Math.round(exited - lastRequest.at) : null,
        phases,
        status: error?.code ?? (error ? null : 0),
        signal: error?.signal ?? null,
      }));
      if (error?.killed) {
        reject(new Error(`fixture process exceeded its ${options.timeout} ms limit`, { cause: error }));
        return;
      }
      if (error && typeof error.code !== "number") {
        reject(error);
      } else {
        resolve({ status: error?.code ?? 0, output: `${stdout}\n${stderr.replace(timeline, "")}`, phases });
      }
    });
    child.once("exit", () => { processExit = performance.now(); });
  });
}

test("the installer explanation excludes wrapper timestamps", async (t) => {
  const result = await runTimedProcess(t, process.execPath, ["-e",
    'process.stderr.write("TIMELINE 1796855000000 installer end\\r\\ninstaller failed\\n"); process.exitCode = 1;'],
  { timeout: 5_000 });
  assert.equal(result.status, 1);
  assert.match(result.output, /installer failed/);
  assert.doesNotMatch(result.output, /500/, "the wrapper timestamp must not explain the HTTP 500");
});

test("a hung fixture fails within its own process limit and leaves later cases runnable", async (t) => {
  await t.test("hung fixture", { timeout: 5_000 }, async (t) => {
    await assert.rejects(
      runTimedProcess(t, process.execPath, ["-e", "setInterval(() => {}, 1000)"], { timeout: 500 }),
      /fixture process exceeded its 500 ms limit/,
    );
  });
  await t.test("following fixture", { timeout: 5_000 }, async (t) => {
    const result = await runTimedProcess(t, process.execPath, ["-e", "process.exit(0)"], { timeout: 3_000 });
    assert.equal(result.status, 0);
  });
});

async function reportDownloadMeasurement(t, mode, measure) {
  try {
    t.diagnostic(`${mode}: ${await measure()}`);
  } catch (error) {
    t.diagnostic(`${mode}: download measurement unavailable: ${error.message}`);
  }
}

test("a download measurement timeout is diagnostic and the next measurement runs", async () => {
  const messages = [];
  const t = { diagnostic: (message) => messages.push(message) };
  await reportDownloadMeasurement(t, "default", () =>
    runTimedProcess(t, process.execPath, ["-e", "setInterval(() => {}, 1000)"], { timeout: 500 }),
  );
  await reportDownloadMeasurement(t, "silent", async () => "elapsedMs=123");
  assert.match(messages.at(-2), /^default: download measurement unavailable: .*500 ms limit/);
  assert.equal(messages.at(-1), "silent: elapsedMs=123");
});

function powershellFixture(root, parentEnv = process.env) {
  const systemRoot = parentEnv.SystemRoot;
  const systemEnv = { SystemRoot: systemRoot, TEMP: root, TMP: root, USERPROFILE: root, LOCALAPPDATA: root };
  // Keep the runner's module settings as supplied. The probe verified a warm cache, and a stale cache would show up in CI timings.
  for (const name of ["PSModulePath", "PSModuleAnalysisCachePath"]) {
    if (parentEnv[name] !== undefined) systemEnv[name] = parentEnv[name];
  }
  return {
    systemRoot,
    powershell: path.join(systemRoot, "System32", "WindowsPowerShell", "v1.0", "powershell.exe"),
    systemEnv,
  };
}

function assertRunnerModuleSettings(systemEnv, parentEnv = process.env) {
  for (const name of ["PSModulePath", "PSModuleAnalysisCachePath"]) {
    if (parentEnv[name] !== undefined) {
      assert.ok(systemEnv[name] === parentEnv[name], `Windows installer fixture must preserve runner variable ${name}`);
    }
  }
}

test("the reduced PowerShell fixture forwards optional module settings", () => {
  const SystemRoot = "C:\\Windows";
  const root = "C:\\fixture";
  const parentEnv = { SystemRoot, PATH: "C:\\parent\\bin", USERPROFILE: "C:\\parent" };
  const isolatedEnv = { SystemRoot, TEMP: root, TMP: root, USERPROFILE: root, LOCALAPPDATA: root };
  const modulePath = "C:\\runner\\modules";
  const cachePath = "C:\\runner\\ModuleAnalysisCache";
  for (const settings of [
    {},
    { PSModulePath: modulePath },
    { PSModuleAnalysisCachePath: cachePath },
    { PSModulePath: modulePath, PSModuleAnalysisCachePath: cachePath },
  ]) {
    const testParentEnv = { ...parentEnv, ...settings };
    const { systemEnv } = powershellFixture(root, testParentEnv);
    assertRunnerModuleSettings(systemEnv, testParentEnv);
    assert.deepEqual(systemEnv, { ...isolatedEnv, ...settings });
  }
});

function assertDownloadProgress(result, release) {
  const phases = result.phases.map(({ phase }) => phase);
  const before = phases.find((phase) => phase.startsWith("caller progress before "));
  const after = phases.find((phase) => phase.startsWith("caller progress after "));
  assert.match(before, /^caller progress before Continue local=(True|False)$/);
  assert.equal(after, before.replace("before ", "after "), "installer must preserve the caller's progress preference and scope");
  assert.deepEqual(phases.filter((phase) => phase.startsWith("request start ")),
    release.requests.map((url) => `request start ${url} progress=SilentlyContinue`),
    "every installer request must suppress the progress display");
}

function assertAlias(result, alias, expected) {
  assert.equal(result.status, 0, result.output);
  assert.ok(existsSync(alias), "upgrade must create or refresh orca.exe");
  assert.equal(execFileSync(alias, ["--version"], { encoding: "utf8", timeout: 5_000 }).trim(), expected,
    "the alias must run the newly installed Risso binary");
  assert.ok(result.output.split(/\r?\n/).some((line) => line.includes(alias) && line.includes("RISSO_NO_ORCA_ALIAS=1")),
    "creating the alias must report its path and opt-out on the same line");
}

function assertNotice(result, binary, version) {
  assert.ok(result.output.split(/\r?\n/).some((line) => line.includes(binary) &&
    line.includes(version) && line.includes("still runs older Orca")), "notice must report the older Orca path and exact version");
}

test("install.ps1 HTTP contract under Windows PowerShell 5.1", { skip: process.platform !== "win32" }, async (t) => {
  const target = { x64: "x86_64-pc-windows-msvc", arm64: "aarch64-pc-windows-msvc" }[process.arch];
  assert.ok(target, "the fixture needs a native Windows Node build");
  const root = mkdtempSync(path.join(os.tmpdir(), "risso installer "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const { systemRoot, powershell, systemEnv } = powershellFixture(root);
  assertRunnerModuleSettings(systemEnv);
  const buildScript = path.join(root, "build-fixtures.ps1");
  const wrapper = path.join(root, "run-fixture.ps1");
  writeFileSync(buildScript, buildFixtures);
  writeFileSync(wrapper, runFixture);
  const setup = await runTimedProcess(t, powershell, [...powershellArgs, buildScript], {
    cwd: root, env: systemEnv, timeout: 90_000,
  });
  assert.equal(setup.status, 0, setup.output);
  const runCase = (name, check, installs = 1) => t.test(name, { timeout: caseTimeoutMs * installs }, check);
  const modern = readFileSync(path.join(root, "modern.zip"));
  const legacy = readFileSync(path.join(root, "legacy.zip"));
  const refresh = readFileSync(path.join(root, "refresh.zip"));

  async function installCase(t, { local, onPath, overrides, previous, ...releaseOptions } = {}) {
    const release = await serveRelease(t, target, { modern, legacy, ...releaseOptions });
    const cwd = previous?.cwd ?? mkdtempSync(path.join(root, "case-"));
    const installDir = path.join(cwd, "bin");
    const earlierPath = path.join(cwd, "earlier");
    mkdirSync(installDir, { recursive: true });
    mkdirSync(earlierPath, { recursive: true });
    const alias = path.join(installDir, "orca.exe");
    const pathOrca = path.join(earlierPath, "orca.exe");
    if (local) copyFileSync(path.join(root, `${local}.exe`), alias);
    if (onPath) copyFileSync(path.join(root, `${onPath}.exe`), pathOrca);
    const env = {
      ...systemEnv, PATH: [earlierPath, installDir, path.join(systemRoot, "System32")].join(";"),
      PATHEXT: ".COM;.EXE;.BAT;.CMD", INSTALL_DIR: installDir, RISSO_VERSION: requestedVersion,
      RISSO_TEST_INSTALLER: installScript, RISSO_TEST_SERVER: release.origin, ...overrides,
    };
    const result = await runTimedProcess(t, powershell, [...powershellArgs, wrapper], {
      cwd, env, timeout: installTimeoutMs,
    }, release.arrivals);
    return { result, release, alias, pathOrca, cwd, risso: path.join(installDir, "risso.exe") };
  }

  await runCase("404 falls back to the legacy archive", async (t) => {
    const { result, release, alias, risso } = await installCase(t, { modernStatus: 404 });
    assert.equal(result.status, 0, result.output);
    assertRequests(release, release.modernName, release.legacyName, `${release.legacyName}.sha256`);
    assertDownloadProgress(result, release);
    assert.match(result.output, /orca 0\.5\.34/, "the fallback must run the legacy executable");
    assert.equal(existsSync(alias), true, "404 must install orca.exe from the legacy archive");
    assert.equal(existsSync(risso), false, "the legacy archive must use the legacy executable name");
  });

  for (const { name, options, diagnostic } of [
    { name: "500 stops before legacy fallback", options: { modernStatus: 500 }, diagnostic: /\b500\b/ },
    { name: "wrong checksum stops before installation", options: { badChecksum: true }, diagnostic: /Checksum mismatch for risso-/ },
    { name: "both 404s name the version and archives", options: { modernStatus: 404, legacyStatus: 404 } },
  ]) {
    await runCase(name, async (t) => {
      const { result, release, alias, risso } = await installCase(t, options);
      assert.notEqual(result.status, 0, `${name} must fail the installation`);
      assert.equal(existsSync(alias) || existsSync(risso), false, `${name} must leave the install unchanged`);
      if (options.badChecksum) {
        assertRequests(release, release.modernName, `${release.modernName}.sha256`);
      } else if (options.legacyStatus === 404) {
        assertRequests(release, release.modernName, release.legacyName);
        assert.ok(result.output.split(/\r?\n/).some((line) =>
          [requestedVersion, release.modernName, release.legacyName].every((value) => line.includes(value))),
          "the missing-release error must name the requested version and both archives");
      } else {
        assertRequests(release, release.modernName);
      }
      assertDownloadProgress(result, release);
      if (diagnostic) assert.match(result.output, diagnostic, `${name} must explain the failure`);
    });
  }

  for (const { name, options } of [
    { name: "fresh install leaves orca.exe absent" },
    { name: "blank Risso overrides defer to Orca overrides", options: { repo: "fixture/legacy", overrides: {
      RISSO_REPO: "", RISSO_VERSION: "", ORCA_REPO: "fixture/legacy", ORCA_VERSION: requestedVersion,
    } } },
    { name: "blank Orca overrides defer to the defaults", options: { releasePath: "latest/download", overrides: {
      RISSO_VERSION: "", ORCA_REPO: "", ORCA_VERSION: "",
    } } },
  ]) {
    await runCase(name, async (t) => {
      const { result, release, alias, risso } = await installCase(t, options);
      assertRequests(release, release.modernName, `${release.modernName}.sha256`);
      assert.equal(result.status, 0, result.output);
      assert.equal(existsSync(risso), true, "the modern archive must install risso.exe");
      assert.equal(existsSync(alias), false, "fresh installation must leave orca.exe absent");
    });
  }

  await runCase("installed Orca 0.5 is replaced and a Risso alias is refreshed", async (t) => {
    const upgrade = await installCase(t, { local: "Orca" });
    assertAlias(upgrade.result, upgrade.alias, "risso 0.6.0");
    assert.doesNotMatch(upgrade.result.output, /still runs older Orca/, "a Risso alias must not be reported as older Orca");
    const reinstall = await installCase(t, { modern: refresh, previous: upgrade });
    assertAlias(reinstall.result, reinstall.alias, "risso 0.6.1");
    assert.doesNotMatch(reinstall.result.output, /still runs older Orca/, "a refreshed Risso alias must not be reported as older Orca");
  }, 2);

  await runCase("a foreign orca.exe stays in place despite a PATH upgrade", async (t) => {
    const { result, alias, pathOrca } = await installCase(t, { local: "Foreign", onPath: "Orca" });
    assert.equal(result.status, 0, result.output);
    assert.equal(digest(readFileSync(alias)), digest(readFileSync(path.join(root, "Foreign.exe"))),
      "a foreign executable must be preserved when only a later version line resembles Orca");
    assert.ok(result.output.includes(`Left existing command at ${alias} in place.`), "the installer must report leaving a foreign orca.exe alone");
    assertNotice(result, pathOrca, "orca 0.5.34");
  });

  await runCase("Orca 0.5 elsewhere on PATH creates an alias and a notice", async (t) => {
    const { result, alias, pathOrca } = await installCase(t, { onPath: "Orca" });
    assertAlias(result, alias, "risso 0.6.0");
    assertNotice(result, pathOrca, "orca 0.5.34");
  });

  await runCase("the alias opt-out still reports the older Orca on PATH", async (t) => {
    const { result, alias, pathOrca } = await installCase(t, { onPath: "Pilion", overrides: { RISSO_NO_ORCA_ALIAS: "1" } });
    assert.equal(result.status, 0, result.output);
    assert.equal(existsSync(alias), false, "the opt-out must prevent alias creation on upgrade");
    assertNotice(result, pathOrca, "orca 0.4.31");
  });

  await runCase("the alias opt-out keeps and reports Orca 0.5 in INSTALL_DIR", async (t) => {
    const { result, alias, risso } = await installCase(t, { local: "Orca", overrides: { RISSO_NO_ORCA_ALIAS: "1" } });
    assert.equal(result.status, 0, result.output);
    assert.ok(existsSync(risso), "the opt-out must still install Risso");
    assert.deepEqual(readFileSync(alias), readFileSync(path.join(root, "Orca.exe")),
      "the opt-out must leave the installed Orca executable in place");
    assertNotice(result, alias, "orca 0.5.34");
  });

});

test("PowerShell download progress measurements", { skip: process.platform !== "win32" }, async (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "risso installer progress "));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const { powershell, systemEnv } = powershellFixture(root);
  assertRunnerModuleSettings(systemEnv);
  const measurement = path.join(root, "measure-download.ps1");
  writeFileSync(measurement, measureDownload);
  const body = Buffer.alloc(26 * 1024 * 1024);
  for (const mode of ["default", "silent"]) {
    await reportDownloadMeasurement(t, mode, async () => {
      const release = await serveRelease(t, "progress", { modern: body, legacy: Buffer.alloc(0) });
      const destination = path.join(root, `${mode}-progress.zip`);
      const result = await runTimedProcess(t, powershell, [...powershellArgs, measurement], {
        cwd: root, timeout: progressTimeoutMs, env: {
          ...systemEnv, RISSO_TEST_PROGRESS: mode, RISSO_TEST_DESTINATION: destination,
          RISSO_TEST_DOWNLOAD: `${release.origin}${release.url}/${release.modernName}`,
        },
      }, release.arrivals);
      if (result.status !== 0) return `download exited ${result.status}: ${result.output.trim()}`;
      return `${result.output.trim()} bytes=${statSync(destination).size}`;
    });
  }
});

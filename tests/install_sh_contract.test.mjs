import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import { spawn, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import { once } from "node:events";
import test from "node:test";

const root = path.resolve(import.meta.dirname, "..");
const installScript = path.join(root, "install.sh");
const scratchRoot = "/Users/qingyun/Library/Caches/risso-verify/task9-fix1";
const target = "aarch64-apple-darwin";
const version = "v0.6.0";

function archiveFixture(directory, binary, filename) {
  const stage = path.join(directory, `${binary}-stage`);
  mkdirSync(stage, { recursive: true });
  writeFileSync(path.join(stage, binary), `#!/bin/sh\nprintf '%s\\n' '${binary} 0.6.0'\n`);
  chmodSync(path.join(stage, binary), 0o755);
  writeFileSync(path.join(stage, "LICENSE"), "fixture\n");
  const archive = path.join(directory, filename);
  const result = spawnSync("tar", ["-C", stage, "-czf", archive, binary, "LICENSE"], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
  const digest = createHash("sha256").update(readFileSync(archive)).digest("hex");
  writeFileSync(`${archive}.sha256`, `${digest}  ${filename}\n`);
}

function writeWrapper(directory, tool, serverBase, realTool) {
  const wrapper = path.join(directory, tool);
  writeFileSync(
    wrapper,
    `#!/bin/sh
set -eu
rewritten=""
for argument in "$@"; do
  case "$argument" in
    https://github.com/*) argument="${serverBase}\${argument#https://github.com}" ;;
  esac
  if [ -n "$rewritten" ]; then rewritten="$rewritten\n"; fi
  rewritten="$rewritten$argument"
done
exec ${realTool} $(printf '%s\\n' "$rewritten")
`,
  );
  chmodSync(wrapper, 0o755);
}

function makeSystemPath(directory, includeWget) {
  mkdirSync(directory, { recursive: true });
  const commands = ["uname", "tar", "awk", "mktemp", "shasum", "sha256sum", "mkdir", "rm", "cp", "chmod", "ln", "mv", "cat"];
  for (const command of commands) {
    const source = ["/usr/bin", "/bin", "/opt/homebrew/bin"].map((prefix) => path.join(prefix, command)).find(existsSync);
    if (source) symlinkSync(source, path.join(directory, command));
  }
  if (includeWget) symlinkSync("/opt/homebrew/bin/wget", path.join(directory, "wget"));
}

async function startServer(fixtureDir, mode) {
  const requests = [];
  const server = createServer((request, response) => {
    requests.push(request.url);
    const requestPath = request.url ?? "/";
    const rissoArchive = `/echoVic/risso/releases/download/${version}/risso-${target}.tar.gz`;
    const rissoChecksum = `${rissoArchive}.sha256`;
    const orcaArchive = `/echoVic/risso/releases/download/${version}/orca-${target}.tar.gz`;
    const orcaChecksum = `${orcaArchive}.sha256`;
    let status = 200;
    let file;
    if (requestPath === rissoArchive || requestPath === rissoChecksum) {
      status = mode === "404" ? 404 : mode === "500" ? 500 : 200;
      file = requestPath === rissoArchive ? `risso-${target}.tar.gz` : `risso-${target}.tar.gz.sha256`;
    } else if (requestPath === orcaArchive || requestPath === orcaChecksum) {
      file = requestPath === orcaArchive ? `orca-${target}.tar.gz` : `orca-${target}.tar.gz.sha256`;
    }
    if (status !== 200 || !file) {
      response.writeHead(status);
      response.end(status === 200 ? "missing" : "error");
      return;
    }
    response.writeHead(200, { "content-type": "application/octet-stream" });
    response.end(readFileSync(path.join(fixtureDir, file)));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address === "object");
  return { server, requests, base: `http://127.0.0.1:${address.port}` };
}

function runInstall({ wrapperDir, systemDir, home, installDir, base, extraEnv = {} }) {
  const pathValue = `${wrapperDir}:${systemDir}`;
  return new Promise((resolve, reject) => {
    const child = spawn("/bin/sh", [installScript], {
      cwd: root,
      env: {
        ...process.env,
        NODE_OPTIONS: undefined,
        HOME: home,
        INSTALL_DIR: installDir,
        RISSO_VERSION: version,
        RISSO_NON_INTERACTIVE: "1",
        PATH: pathValue,
        RISSO_TEST_SERVER: base,
        ...extraEnv,
      },
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("error", reject);
    child.on("close", (status, signal) => resolve({ status, signal, stdout, stderr, output: `${stdout}${stderr}` }));
  });
}

function assertInstalled(directory, name) {
  const binary = path.join(directory, name);
  assert.equal(existsSync(binary), true, `${name} was not installed`);
  assert.match(readFileSync(binary, "utf8"), new RegExp(`${name} 0\\.6\\.0`));
}

async function runCases(t, tool) {
  const toolPath = tool === "curl" ? "/usr/bin/curl" : "/opt/homebrew/bin/wget";
  if (!existsSync(toolPath)) {
    t.skip(`${tool} is not installed`);
    return;
  }
  const scenarios = [
    "modern archive installs risso and relative orca alias",
    "404 falls back to the legacy orca archive",
    "500 stops without requesting the legacy archive",
    "connection refused stops without installing anything",
    "regular orca file is replaced by the alias",
    "orca directory is kept with a warning",
    "RISSO_NO_ORCA_ALIAS disables the alias",
  ];
  for (const scenario of scenarios) {
    await t.test(`${tool}: ${scenario}`, async () => {
      const testDir = mkdtempSync(path.join(scratchRoot, `install-${tool}-`));
      const fixtureDir = path.join(testDir, "fixtures");
      const wrapperDir = path.join(testDir, "bin");
      const systemDir = path.join(testDir, "system");
      const home = path.join(testDir, "home");
      const installDir = path.join(testDir, "install");
      mkdirSync(fixtureDir, { recursive: true });
      mkdirSync(wrapperDir, { recursive: true });
      makeSystemPath(systemDir, tool === "wget");
      mkdirSync(home, { recursive: true });
      mkdirSync(installDir, { recursive: true });
      archiveFixture(fixtureDir, "risso", `risso-${target}.tar.gz`);
      archiveFixture(fixtureDir, "orca", `orca-${target}.tar.gz`);
      const mode = scenario.includes("404") ? "404" : scenario.includes("500") ? "500" : "200";
      const serverInfo = scenario.includes("connection refused") ? null : await startServer(fixtureDir, mode);
      const base = serverInfo?.base ?? "http://127.0.0.1:1";
      writeWrapper(wrapperDir, tool, base, toolPath);
      try {
        if (scenario.includes("regular orca")) writeFileSync(path.join(installDir, "orca"), "old\n");
        if (scenario.includes("orca directory")) mkdirSync(path.join(installDir, "orca"));
        const result = await runInstall({
          wrapperDir,
          systemDir,
          home,
          installDir,
          base,
          extraEnv: scenario.includes("NO_ORCA") ? { RISSO_NO_ORCA_ALIAS: "1" } : {},
        });
        if (scenario.includes("modern archive") || scenario.includes("regular orca")) {
          assert.equal(result.status, 0, result.output);
          assertInstalled(installDir, "risso");
          assert.equal(realpathSync(path.join(installDir, "orca")), realpathSync(path.join(installDir, "risso")));
          assert.equal(readFileSync(path.join(installDir, "orca"), "utf8"), readFileSync(path.join(installDir, "risso"), "utf8"));
        } else if (scenario.includes("404")) {
          assert.equal(result.status, 0, result.output);
          assertInstalled(installDir, "orca");
          assert.equal(existsSync(path.join(installDir, "risso")), false);
          assert.ok(serverInfo.requests.some((request) => request?.endsWith(`/orca-${target}.tar.gz`)));
        } else if (scenario.includes("500")) {
          assert.notEqual(result.status, 0, result.output);
          assert.equal(existsSync(path.join(installDir, "risso")), false);
          assert.equal(existsSync(path.join(installDir, "orca")), false);
          assert.equal(serverInfo.requests.some((request) => request?.endsWith(`/orca-${target}.tar.gz`)), false);
          assert.match(result.output, /500|HTTP/);
        } else if (scenario.includes("connection refused")) {
          assert.notEqual(result.status, 0, result.output);
          assert.equal(existsSync(path.join(installDir, "risso")), false);
          assert.equal(existsSync(path.join(installDir, "orca")), false);
        } else if (scenario.includes("directory")) {
          assert.equal(result.status, 0, result.output);
          assertInstalled(installDir, "risso");
          assert.equal(existsSync(path.join(installDir, "orca")), true);
          assert.equal(realpathSync(path.join(installDir, "orca")), path.join(installDir, "orca"));
          assert.match(result.output, /skipping orca alias/);
        } else if (scenario.includes("disables")) {
          assert.equal(result.status, 0, result.output);
          assertInstalled(installDir, "risso");
          assert.equal(existsSync(path.join(installDir, "orca")), false);
        }
      } finally {
        serverInfo?.server.closeAllConnections?.();
        serverInfo?.server.close();
        rmSync(testDir, { recursive: true, force: true });
      }
    });
  }
}

test("install.sh HTTP fallback contract", async (t) => {
  await runCases(t, "curl");
  await runCases(t, "wget");
});

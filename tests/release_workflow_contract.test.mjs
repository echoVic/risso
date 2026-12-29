import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

const root = path.resolve(import.meta.dirname, "..");
const workflow = readFileSync(path.join(root, ".github", "workflows", "release.yml"), "utf8");
const verifyWorkflow = readFileSync(path.join(root, ".github", "workflows", "verify-release.yml"), "utf8");
const windowsWorkflow = readFileSync(path.join(root, ".github", "workflows", "windows-ci.yml"), "utf8");
const tuiWorkflow = readFileSync(path.join(root, ".github", "workflows", "tui-e2e.yml"), "utf8");
const runtimeWorkflow = readFileSync(path.join(root, ".github", "workflows", "runtime-contract.yml"), "utf8");

test("release artifact hook check rejects and accepts binary fixtures", (t) => {
  const directory = mkdtempSync(path.join(os.tmpdir(), "release-hook-artifact-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const contaminated = path.join(directory, "contaminated");
  const clean = path.join(directory, "clean");
  writeFileSync(contaminated, Buffer.concat([Buffer.from([0, 1, 2]), Buffer.from("TEST_MIGRATION_PROCESS_TABLE")]));
  writeFileSync(clean, Buffer.from("release executable fixture"));
  const check = (file) => spawnSync(process.execPath,
    [path.join(root, "scripts/release/check-migration-hook-absent.mjs"), file], { encoding: "utf8" });
  const rejected = check(contaminated);
  assert.ifError(rejected.error);
  assert.equal(rejected.status, 1, "a binary containing the hook suffix must fail verification");
  assert.match(rejected.stderr, /release binary contains the migration test hook string/);
  for (const name of [
    "RISSO_TEST_DEEPSEEK_WEB_ORIGIN",
    "RISSO_TEST_BRAVE_ORIGIN",
    "RISSO_TEST_EXA_ORIGIN",
  ]) {
    const originContaminated = path.join(directory, name);
    writeFileSync(originContaminated, Buffer.from(name));
    const originRejected = check(originContaminated);
    assert.ifError(originRejected.error);
    assert.equal(originRejected.status, 1, `${name} must fail release verification`);
    assert.match(originRejected.stderr, new RegExp(`release binary contains .*${name}`));
  }
  const accepted = check(clean);
  assert.ifError(accepted.error);
  assert.equal(accepted.status, 0, accepted.stderr);
});

test("release workflows check each built release binary for test-only hooks", () => {
  assert.match(workflow, /cargo build --release --target \$\{\{ matrix\.target \}\} --locked\s+- name: Check release binary omits test-only hooks\s+run: node scripts\/release\/check-migration-hook-absent\.mjs "target\/\$\{\{ matrix\.target \}\}\/release\/\$\{\{ matrix\.binary \}\}"/,
    "every release matrix member must check its binary before packaging");
  assert.match(windowsWorkflow, /cargo build --release --locked\s+node scripts\/release\/check-migration-hook-absent\.mjs "target\/release\/risso\.exe"\s+& "\.\/target\/release\/risso\.exe" --version/,
    "the native Windows release build must check its binary before the smoke test");
  const checkerSource = readFileSync(path.join(root, "scripts/release/check-migration-hook-absent.mjs"), "utf8");
  for (const name of [
    "RISSO_TEST_DEEPSEEK_WEB_ORIGIN",
    "RISSO_TEST_BRAVE_ORIGIN",
    "RISSO_TEST_EXA_ORIGIN",
  ]) {
    assert.match(checkerSource, new RegExp(name), `${name} must be checked in release binaries`);
  }
  const directory = path.join(root, ".github", "workflows");
  for (const file of readdirSync(directory).filter((name) => /\.ya?ml$/.test(name))) {
    const errors = scanReleaseBuilds(readFileSync(path.join(directory, file), "utf8"), file);
    assert.deepEqual(errors, [], errors.join("; "));
  }
});

const workflowStepStart = /^-(?:\s+|$)/;
const checker = "node scripts/release/check-migration-hook-absent.mjs";
const checkBinary = /^node\s+scripts\/release\/check-migration-hook-absent\.mjs\s+("[^"]+"|'[^']+'|[^\s"';&|#<>]+)$/;
const cargoBuild = /(?:^|[\s"'&])cargo(?:\.exe)?\s+(?:(?:\+\S+|-(?:[CZ]|-(?:color|config|manifest-path))\s+(?:"[^"]*"|'[^']*'|\S+)|-\S+)\s+)*(?:build|b)(?=\s|$)/i;
const shellWords = /(?:\$\{\{[^}]*\}\}|"[^"]*"|'[^']*'|[^\s"';&|#<>])+|[;&|#<>]/g;

function unquote(value) {
  const quoted = /^(?:"([^"]*)"|'([^']*)')$/.exec(value);
  return quoted?.[1] ?? quoted?.[2] ?? value;
}

function readWorkflowStep(lines) {
  const [first, ...rest] = lines;
  const dash = workflowStepStart.exec(first.text)[0];
  const inlineField = first.text.slice(dash.length);
  const indent = inlineField ? first.indent + dash.length : rest[0]?.indent;
  const fields = inlineField ? [{ ...first, indent, text: inlineField }, ...rest] : rest;
  const property = /^(?:"([\w-]+)"|'([\w-]+)'|([\w-]+))\s*:\s*(.*)$/;
  const properties = new Map();
  let runLines = [];
  let folded = false;
  for (const [index, line] of fields.entries()) {
    if (line.indent !== indent) continue;
    const match = property.exec(line.text);
    if (!match) continue;
    const key = match[1] ?? match[2] ?? match[3];
    const value = match[4];
    properties.set(key, value);
    if (key !== "run") continue;
    if (/^[|>][1-9]?[+-]?(?:\s+#.*)?$/.test(value)) {
      const end = fields.findIndex((next, i) => i > index && next.indent <= indent);
      runLines = fields.slice(index + 1, end === -1 ? fields.length : end);
      folded = value.startsWith(">") && runLines.length > 1;
    } else {
      runLines = [{ ...line, text: unquote(value) }];
    }
  }
  if (folded) {
    // Detect a folded release command even when its arguments are on different lines.
    return { properties, commands: [{ ...runLines[0], text: runLines.map(({ text }) => text).join(" ") }], folded };
  }
  const commands = [];
  for (const line of runLines) {
    const previous = commands.at(-1);
    if (previous && /[\\`]$/.test(previous.text)) {
      previous.text = `${previous.text.slice(0, -1)} ${line.text}`;
    } else {
      commands.push({ ...line });
    }
  }
  return { properties, commands, folded };
}

function releaseBuildArguments(command) {
  const cargo = cargoBuild.exec(command);
  if (!cargo) return null;
  const rest = command.slice(cargo.index + cargo[0].length);
  const args = [];
  for (const [word] of rest.matchAll(shellWords)) {
    if (/^[;&|#<>]$/.test(word)) break;
    args.push(unquote(word));
  }
  if (args.includes("--release") || args.includes("-r") || cargoOption(args, "--profile") === "release") {
    return args;
  }
  return null;
}

function cargoOption(args, name) {
  const index = args.findIndex((arg) => arg === name || arg.startsWith(`${name}=`));
  if (index === -1) return undefined;
  return unquote(args[index] === name ? args[index + 1] ?? "" : args[index].slice(name.length + 1));
}

function releaseBinary(args, runner) {
  const target = cargoOption(args, "--target");
  const directory = cargoOption(args, "--target-dir") ?? "target";
  const packageName = cargoOption(args, "--package") ?? cargoOption(args, "-p");
  const binaryName = cargoOption(args, "--bin");
  if (!binaryName && packageName && packageName !== "orca-agent") return null;
  if (args.some((arg) => /^--(?:lib|examples?|benches|bench|tests?)(?:=|$)/.test(arg))) return null;
  const binary = binaryName ?? (target === "${{ matrix.target }}" ? "${{ matrix.binary }}" : "risso");
  const windows = target ? /-windows-/.test(target) : /^windows-/.test(runner);
  return [directory, target, "release", binary + (windows ? ".exe" : "")].filter(Boolean).join("/");
}

// Read direct Cargo builds in workflow run steps. This scan cannot see cross,
// cargo install, builds inside called scripts, or a later PowerShell command
// masking a failed check in the same script.
function scanReleaseBuilds(source, file = "workflow.yml") {
  const lines = source.split(/\r?\n/)
    .map((line, index) => ({ text: line.trim(), indent: line.length - line.trimStart().length, number: index + 1 }))
    .filter(({ text }) => text && !text.startsWith("#"));
  const errors = [];
  for (const [index, header] of lines.entries()) {
    if (/^(?:steps:\s*\[|-\s*\{)/.test(header.text)
        && /\brun:/.test(header.text) && releaseBuildArguments(header.text)) {
      errors.push(`${file}:${header.number} must check its release artifact using block-style workflow steps with run: fields`);
    }
    if (!/^steps:\s*(?:#.*)?$/.test(header.text)) continue;
    const job = lines.slice(0, index).findLastIndex((line) => line.indent < header.indent);
    const nextJob = lines.findIndex((line, i) => i > index && line.indent < header.indent);
    const runnerField = lines.slice(job + 1, nextJob === -1 ? lines.length : nextJob)
      .find((line) => line.indent === header.indent && line.text.startsWith("runs-on:"));
    const runner = unquote(runnerField?.text.slice("runs-on:".length).trim() ?? "");
    const stepIndent = lines[index + 1]?.indent;
    if (stepIndent === undefined || stepIndent < header.indent) continue;
    const steps = [];
    let cursor = index + 1;
    while (lines[cursor]?.indent === stepIndent && workflowStepStart.test(lines[cursor].text)) {
      let end = cursor + 1;
      while (lines[end]?.indent > stepIndent) end += 1;
      steps.push(readWorkflowStep(lines.slice(cursor, end)));
      cursor = end;
    }
    for (const [stepIndex, step] of steps.entries()) {
      for (const [commandIndex, command] of step.commands.entries()) {
        const args = releaseBuildArguments(command.text);
        if (!args) continue;
        const binary = releaseBinary(args, runner);
        if (!binary) {
          errors.push(`${file}:${command.number} must check its release artifact. Build the root binary or name the binary with --bin.`);
          continue;
        }
        const nextInScript = step.commands[commandIndex + 1];
        const checkStep = nextInScript ? step : steps[stepIndex + 1];
        const check = nextInScript ?? checkStep?.commands[0];
        const argument = checkBinary.exec(check?.text ?? "")?.[1];
        const checked = !step.folded && argument && unquote(argument).replace(/^\.\//, "") === binary
          && checkStep.properties.get("working-directory") === step.properties.get("working-directory")
          && !checkStep.properties.has("if") && !checkStep.properties.has("continue-on-error");
        if (!checked) {
          errors.push(`${file}:${command.number} must check its release artifact with ${checker} "${binary}" `
            + "as the next command or step, with inline run or a literal run block in the same working directory, "
            + "on its own line in a step without if or continue-on-error");
        }
      }
    }
  }
  return errors;
}

function workflowSnippet(build, check = "") {
  return `jobs:\n  verify:\n    runs-on: windows-latest\n    steps:\n${build}${check}`;
}

function buildStep(command, extra = "") {
  return `      - name: Build\n        run: ${command}${extra}\n`;
}

const fixtureCheck = `${checker} "target/release/risso.exe"`;
function artifactStep({ command = fixtureCheck, before = "", after = "" } = {}) {
  return `      - name: Check release artifact\n${before}        run: ${command}\n${after}`;
}

function expectUncoveredBuild(source) {
  const errors = scanReleaseBuilds(source, "fixture.yml");
  assert.equal(errors.length, 1, source);
  assert.match(errors[0], /fixture\.yml:\d+ must check its release artifact/);
  return errors[0];
}

for (const command of [
  "cargo --locked build --release",
  "cargo b --release",
  "cargo build -r",
  "cargo build --profile release",
  "cargo build --profile=release",
  '"cargo +stable build --release"',
  "& cargo.exe build --release",
]) {
  test(`workflow scan requires a check after ${command}`, () => {
    expectUncoveredBuild(workflowSnippet(buildStep(command)));
  });
}

for (const [shell, continuation] of [["bash", "\\"], ["pwsh", "`"]]) {
  const build = `      - shell: ${shell}\n        run: |\n          cargo build ${continuation}\n            --release\n`;
  test(`workflow scan joins ${shell} continuations before finding release builds`, () => {
    expectUncoveredBuild(workflowSnippet(build));
    assert.deepEqual(scanReleaseBuilds(workflowSnippet(build, artifactStep())), []);
  });
}

const releaseCommand = "cargo build --release";
test("workflow scan requires a check for a build step starting with a bare dash", () => {
  const build = `      -\n        name: Build\n        run: ${releaseCommand}\n`;
  expectUncoveredBuild(workflowSnippet(build));
  assert.deepEqual(scanReleaseBuilds(workflowSnippet(build, artifactStep())), []);
});

for (const suffix of [" || true", " && echo hidden", "; echo hidden"]) {
  test(`workflow scan rejects a check followed by ${suffix.trim()}`, () => {
    const check = fixtureCheck + suffix;
    expectUncoveredBuild(workflowSnippet(buildStep(releaseCommand), artifactStep({ command: check })));
    expectUncoveredBuild(workflowSnippet(buildStep(`|\n          ${releaseCommand}\n          ${check}`)));
  });
}

for (const field of ["if: false", "continue-on-error: true"]) {
  for (const position of ["before", "after"]) {
    test(`workflow scan rejects ${field} ${position} the check's run field`, () => {
      const gate = { [position]: `        ${field}\n` };
      expectUncoveredBuild(workflowSnippet(buildStep(releaseCommand), artifactStep(gate)));
    });
  }
}

test("workflow scan rejects a check of the wrong file", () => {
  const error = expectUncoveredBuild(workflowSnippet(
    buildStep(releaseCommand), artifactStep({ command: `${checker} README.md` }),
  ));
  assert.match(error, /target\/release\/risso\.exe/);
});

test("workflow scan requires the target-specific binary of a cross-build", () => {
  const build = buildStep(`${releaseCommand} --target=aarch64-unknown-linux-gnu`);
  expectUncoveredBuild(workflowSnippet(build, artifactStep()));
  const correct = `${checker} target/aarch64-unknown-linux-gnu/release/risso`;
  assert.deepEqual(scanReleaseBuilds(workflowSnippet(build, artifactStep({ command: correct }))), []);
});

test("workflow scan requires the binary named by the build", () => {
  const build = buildStep(`${releaseCommand} -p orca-windows-runner --bin risso-windows-runner`);
  expectUncoveredBuild(workflowSnippet(build, artifactStep()));
  const correct = `${checker} target/release/risso-windows-runner.exe`;
  assert.deepEqual(scanReleaseBuilds(workflowSnippet(build, artifactStep({ command: correct }))), []);
});

test("workflow scan will not credit a Risso binary check for a library-only build", () => {
  const build = buildStep(`${releaseCommand} --lib -p orca-platform`);
  assert.match(expectUncoveredBuild(workflowSnippet(build, artifactStep())), /name the binary with --bin/);
});

for (const [layout, build, check] of [
  ["shell before the check's run", buildStep(releaseCommand), artifactStep({ before: "        shell: pwsh\n" })],
  ["env after the build's run", buildStep(releaseCommand, "\n        env:\n          CARGO_TERM_COLOR: always"), artifactStep()],
  ["a block ending in the build", buildStep(`|\n          ${releaseCommand}`), artifactStep()],
  ["two compact run steps", `      - run: ${releaseCommand}\n`, `      - run: ${fixtureCheck}\n`],
  ["a check on the next script line", buildStep(`|\n          ${releaseCommand}\n          ${fixtureCheck}`), ""],
]) {
  test(`workflow scan accepts ${layout}`, () => {
    assert.deepEqual(scanReleaseBuilds(workflowSnippet(build, check)), []);
  });
}

test("workflow scan gives the supported layout for a release build in a flow step", () => {
  const build = `      - {name: Build, run: ${releaseCommand} }\n`;
  assert.match(expectUncoveredBuild(workflowSnippet(build)), /block-style workflow steps/);
});

test("workflow scan gives the supported layout for release builds in folded scripts", () => {
  const build = buildStep(`>\n          ${releaseCommand}\n          ${fixtureCheck}`);
  assert.match(expectUncoveredBuild(workflowSnippet(build)), /inline run or a literal run block/);
});

test("release uses npm trusted publishing instead of a long-lived token", () => {
  assert.match(workflow, /Verify repository version sync\n\s+run: node scripts\/release\/verify-version-sync\.mjs/);
  assert.match(workflow, /npm:\n[\s\S]*permissions:\n\s+contents: read\n\s+id-token: write/);
  assert.match(workflow, /npm:\n[\s\S]*node-version: 22\.14\.0/);
  assert.doesNotMatch(workflow, /npm-auth:/);
  assert.doesNotMatch(workflow, /NPM_TOKEN/);
  assert.doesNotMatch(workflow, /npm whoami/);
  assert.match(workflow, /release:[\s\S]*needs: \[build, version, npm-trust\]/);
  assert.doesNotMatch(workflow, /NPM_TOKEN is not configured; npm publish skipped/);
});

test("GitHub Releases include the versioned release notes", () => {
  const version = workflow.slice(workflow.indexOf("\n  version:"), workflow.indexOf("\n  build:"));
  const build = workflow.slice(workflow.indexOf("\n  build:"), workflow.indexOf("\n  npm-trust:"));
  const release = workflow.slice(workflow.indexOf("\n  release:"), workflow.indexOf("\n  npm:"));
  assert.match(version, /notes_path: \$\{\{ steps\.version\.outputs\.notes_path \}\}/);
  assert.match(build, /needs: \[test, version\]/);
  assert.match(release, /uses: actions\/checkout@v5/);
  assert.match(release, /body_path: \$\{\{ needs\.version\.outputs\.notes_path \}\}/);
  assert.match(release, /generate_release_notes: true/);
});

function runVersionStep(t, tag, files) {
  const version = workflow.slice(workflow.indexOf("\n  version:"), workflow.indexOf("\n  build:"));
  const script = version.match(/- id: version\n[\s\S]*?\n        run: \|\n([\s\S]+)$/)?.[1];
  assert.ok(script, "the version job must contain its Bash step");
  const cwd = mkdtempSync(path.join(os.tmpdir(), "release-version-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  writeFileSync(path.join(cwd, "Cargo.toml"), `version = "${tag.slice(1)}"\n`);
  mkdirSync(path.join(cwd, "docs", "releases"), { recursive: true });
  for (const file of files) {
    writeFileSync(path.join(cwd, "docs", "releases", file), "# Release notes\n");
  }
  const output = path.join(cwd, "outputs");
  writeFileSync(output, "");
  const result = spawnSync("bash", ["--noprofile", "--norc", "-e", "-o", "pipefail", "-c", script], {
    cwd,
    encoding: "utf8",
    env: { ...process.env, GITHUB_REF_TYPE: "tag", GITHUB_REF_NAME: tag, GITHUB_OUTPUT: output },
  });
  assert.ifError(result.error);
  return { ...result, outputs: readFileSync(output, "utf8") };
}

for (const [tag, files, expected] of [
  ["v0.6.0", ["v0.6.0.md"], "v0.6.0.md"],
  ["v0.6.0-rc.1", ["v0.6.0.md", "v0.6.0-rc.1.md"], "v0.6.0-rc.1.md"],
  ["v0.6.0-rc.1", ["v0.6.0.md"], "v0.6.0.md"],
]) {
  test(`version resolves ${tag} release notes to ${expected}`, (t) => {
    const result = runVersionStep(t, tag, files);
    assert.equal(result.status, 0, result.stderr);
    assert.ok(result.outputs.split("\n").includes(`notes_path=docs/releases/${expected}`), result.outputs);
  });
}

test("version rejects a release candidate without either notes file", (t) => {
  const result = runVersionStep(t, "v0.6.0-rc.1", []);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /docs\/releases\/v0\.6\.0-rc\.1\.md/);
  assert.match(result.stderr, /docs\/releases\/v0\.6\.0\.md/);
  assert.equal(result.outputs, "");
});

test("npm trust is proven before any public asset exists", () => {
  const trust = workflow.slice(workflow.indexOf("  npm-trust:"), workflow.indexOf("  release:"));
  assert.match(trust, /permissions:\n\s+id-token: write/);
  assert.match(trust, /audience=npm:registry\.npmjs\.org/);
  assert.match(trust, /for name in risso orca/);
  assert.match(trust, /oidc\/token\/exchange\/package\/@blade-ai%2f\$\{name\}/);
  assert.match(trust, /echoVic\/risso, workflow release\.yml/);
  // A successful exchange is 201 Created, not 200.
  assert.doesNotMatch(trust, /"\$status" != 200/);
  assert.match(trust, /\^2\[0-9\]\[0-9\]\$/);
});

test("npm publishes with an npm that performs the OIDC exchange", () => {
  const npmJob = workflow.slice(workflow.indexOf("\n  npm:\n"), workflow.indexOf("npm-release-assets:"));
  const pinned = npmJob.match(/npm install -g npm@(\d+)\.(\d+)\.(\d+)/);
  assert.ok(pinned, "the npm job must install a pinned npm");
  const [major, minor, patch] = pinned.slice(1).map(Number);
  assert.ok(major > 11 || (major === 11 && (minor > 5 || (minor === 5 && patch >= 1))), "npm >= 11.5.1");
});

test("every published package names the repository its provenance comes from", () => {
  const risso = JSON.parse(readFileSync(path.join(root, "npm", "risso", "package.json"), "utf8"));
  const main = JSON.parse(readFileSync(path.join(root, "npm", "orca", "package.json"), "utf8"));
  const platform = JSON.parse(readFileSync(path.join(root, "npm", "platform-package.json"), "utf8"));
  for (const manifest of [risso, main, platform]) {
    assert.equal(manifest.repository.url, "git+https://github.com/echoVic/risso.git");
  }
});

test("npm publishes six platform versions, then risso, then the bridge", () => {
  const publish = workflow.slice(workflow.indexOf("- name: Publish npm packages"), workflow.indexOf("npm-release-assets:"));
  const names = ["darwin-arm64", "darwin-x64", "linux-arm64", "linux-x64", "win32-arm64", "win32-x64"];
  let cursor = -1;
  for (const name of names) {
    const next = publish.indexOf(name, cursor + 1);
    assert.ok(next > cursor, `${name} must appear in publication order`);
    cursor = next;
  }
  const risso = publish.indexOf('blade-ai-risso-${version}.tgz', cursor + 1);
  const bridge = publish.indexOf('blade-ai-orca-${version}.tgz', risso + 1);
  assert.ok(risso > cursor, "the risso package must follow every platform package");
  assert.ok(bridge > risso, "the bridge must follow the risso package");
  assert.match(publish, /package_version" != "\$version"[\s\S]*?tags\["\$tarball"\]=native/);
  assert.match(publish, /\$version" == \*-\*[\s\S]*?tags\["\$tarball"\]=next/);
  assert.match(publish, /tags\["\$tarball"\]=latest/);
  assert.match(publish, /npm publish "\$tarball"/);
  assert.match(publish, /registry_integrity/);
  assert.match(publish, /registry_output.*E404/s);
  assert.match(publish, /already published with identical integrity/);
});

test("final verification always runs and rejects a partial publication", () => {
  assert.match(workflow, /verify:\n\s+if: \$\{\{ always\(\) && github\.ref_type == 'tag' \}\}/);
  for (const variable of ["RELEASE_RESULT", "NPM_RESULT", "ASSETS_RESULT"]) {
    assert.match(workflow, new RegExp(`test "\\$${variable}" = success`));
  }
});

test("the Windows smoke validates both npm names, the installer aliases, and release bundles", () => {
  const verify = workflow.slice(workflow.indexOf("  verify-windows:"), workflow.indexOf("- name: Smoke the published PowerShell installer"));
  assert.match(verify, /\$packages = @\("@blade-ai\/risso@\$\{\{ needs\.version\.outputs\.version \}\}", "@blade-ai\/orca@\$\{\{ needs\.version\.outputs\.version \}\}"\)/);
  assert.match(verify, /npm install --ignore-scripts --save-exact --prefer-online @packages/);
  assert.match(verify, /node_modules\/@blade-ai\/risso\/bin\/risso\.js/);
  assert.match(verify, /node_modules\/@blade-ai\/orca\/bin\/orca\.js/);
  assert.match(verify, /risso and orca: \$risso/);
  assert.match(verify, /--prefer-online/);

  const installer = workflow.slice(workflow.indexOf("- name: Smoke the published PowerShell installer"), workflow.indexOf("- name: Smoke the installed native Windows runner"));
  assert.match(installer, /foreach \(\$name in @\("risso\.exe", "orca\.exe"\)\)/);
  assert.match(installer, /Unexpected \$name version/);

  const bundles = workflow.slice(workflow.indexOf("- name: Verify the published Windows archive"), workflow.indexOf("  pages:"));
  assert.match(bundles, /risso = @\("risso\.exe", "risso-windows-runner\.exe", "risso-windows-sandbox-setup\.exe", "LICENSE"\)/);
  assert.match(bundles, /orca = @\("orca\.exe", "orca-windows-runner\.exe", "orca-windows-sandbox-setup\.exe", "LICENSE"\)/);
  assert.match(bundles, /foreach \(\$name in @\("risso", "orca"\)\)/);
});

test("the published installer smokes exercise both fresh installs and upgrades", () => {
  for (const [name, source] of [["Release", workflow], ["Verify release", verifyWorkflow]]) {
    const unix = source.split("- name: Smoke the published shell installer")[1]?.split("- name:")[0];
    assert.ok(unix, `${name} must run the shell installer smoke`);
    assert.match(unix, /sh install\.sh\s+test ! -e "\$INSTALL_DIR\/orca"\s+test ! -L "\$INSTALL_DIR\/orca"/,
      `${name} must check that a fresh shell install leaves orca absent`);
    assert.match(unix, /cp "\$INSTALL_DIR\/risso" "\$INSTALL_DIR\/orca"\s+sh install\.sh\s+test "\$\(readlink "\$INSTALL_DIR\/orca"\)" = risso/,
      `${name} must seed an upgrade before checking the shell alias`);
    const windows = source.split("- name: Smoke the published PowerShell installer")[1]?.split("- name:")[0];
    assert.ok(windows, `${name} must run the PowerShell installer smoke`);
    assert.match(windows, /& \.\/install\.ps1 @installer\s+if \(Test-Path -LiteralPath \$aliasPath\)/,
      `${name} must check that a fresh PowerShell install leaves orca.exe absent`);
    assert.match(windows, /Copy-Item -LiteralPath \$rissoPath -Destination \$aliasPath\s+& \.\/install\.ps1 @installer\s+foreach/,
      `${name} must seed an upgrade before checking the Windows alias`);
  }
});

test("Windows x64 CI runs the HTTP installer contract under Windows PowerShell 5.1", () => {
  const x64 = windowsWorkflow.split("  native-x64-checks:")[1]?.split("  native-x64-suite:")[0];
  assert.ok(x64, "Windows CI must define the native x64 checks shard");
  assert.match(x64, /Verify installer downloads under Windows PowerShell 5\.1\s+shell: powershell\s+timeout-minutes: 30\s+run: node --test --test-skip-pattern "PowerShell download progress measurements" tests\/install_ps1_http_contract\.test\.mjs/,
    "Windows x64 must exercise the HTTP installer fixture in CI");
  assert.match(x64, /Run resource-sensitive Windows contracts[\s\S]+?Measure Windows PowerShell download progress\s+if: \$\{\{ !cancelled\(\) \}\}\s+shell: powershell\s+continue-on-error: true\s+timeout-minutes: 7\s+run: node --test --test-name-pattern "PowerShell download progress measurements" tests\/install_ps1_http_contract\.test\.mjs/,
    "download timing must run after the Windows contracts even if an earlier step failed");
});

test("Windows CI and release dry-runs fail when a named Rust filter matches no tests", () => {
  const cargoSubstringFilter = /^\s*cargo test (?:-p [\w-]+ |--test [\w-]+ |--lib |--locked )*[\w:]+(?: |$)/m;
  for (const [name, source] of [["Windows CI", windowsWorkflow], ["Release dry-run", workflow]]) {
    assert.doesNotMatch(source, cargoSubstringFilter, `${name} must use nextest for named filters so empty selections fail`);
    assert.match(
      source,
      /cargo nextest list --workspace --all-targets --locked --color never[\s\S]*?throw "Missing required /,
      `${name} must run a fail-closed nextest inventory check for required Windows contracts`,
    );
    const selected = source.split(/\r?\n/).filter((line) => line.includes("cargo nextest run") && line.includes("-E 'test("));
    for (const command of selected) {
      assert.match(command, /--no-tests=fail\b/, `${name} must fail if this filter is empty: ${command.trim()}`);
    }
  }
});

test("nextest CI profile isolates heavy runtime integration suites without workflow reruns", () => {
  const nextestConfig = readFileSync(path.join(root, ".config", "nextest.toml"), "utf8");
  for (const marker of [
    "binary(=runtime_host)",
    "test(/^subagent_observability_contract::/)",
    "binary(=runtime_surface_interaction)",
    "binary(=subagent_contract)",
    "threads-required = 2",
  ]) {
    assert.ok(nextestConfig.includes(marker), `.config/nextest.toml must serialize heavy runtime contract suites: ${marker}`);
  }
  assert.doesNotMatch(workflow, /Rerun runtime host contracts serially/);
});

test("all Windows shards check the default homes after the test steps", () => {
  const shardSections = windowsWorkflow.split(/\r?\n  native-(?:x64|arm64)-(?:checks|suite):/);
  assert.equal(shardSections.length, 5, "Windows CI must define all 4 x64/ARM64 shard jobs");
  for (const [name, rawJob] of [
    ["x64-checks", shardSections[1]],
    ["x64-suite", shardSections[2].split(/\r?\n  native-x64:/)[0]],
    ["arm64-checks", shardSections[3]],
    ["arm64-suite", shardSections[4].split(/\r?\n  native-arm64:/)[0]],
  ]) {
    assert.ok(rawJob, `Windows CI must define the ${name} shard`);
    const marker = rawJob.indexOf("node scripts/check-ci-test-homes.mjs mark");
    const firstRustOrBoundary = Math.min(
      ...[
        rawJob.indexOf("- name: Validate reviewed platform boundaries"),
        rawJob.indexOf("- name: Build the"),
      ].filter((idx) => idx !== -1),
    );
    assert.ok(marker !== -1 && marker < firstRustOrBoundary,
      `Windows ${name} must mark the default homes before running tests`);
    assert.match(rawJob, /Check that tests left both default homes alone\s+if: \$\{\{ always\(\) \}\}\s+run: node scripts\/check-ci-test-homes\.mjs check\s*$/,
      `Windows ${name} must check both homes even after a failed test step`);
  }
});

test("the Windows home check catches a new home and writes inside an existing home", (t) => {
  const scratch = mkdtempSync(path.join(os.tmpdir(), "ci-test-homes-"));
  t.after(() => rmSync(scratch, { recursive: true, force: true }));
  const profile = path.join(scratch, "profile");
  const orca = path.join(profile, ".orca");
  const risso = path.join(profile, ".risso");
  mkdirSync(orca, { recursive: true });
  const config = path.join(orca, "config.toml");
  writeFileSync(config, "update_check = false\n");
  const run = (mode) => spawnSync(process.execPath, [path.join(root, "scripts/check-ci-test-homes.mjs"), mode], {
    env: { ...process.env, USERPROFILE: profile, RUNNER_TEMP: scratch },
    encoding: "utf8", timeout: 5_000,
  });
  const missingMarker = run("check");
  assert.equal(missingMarker.status, 1);
  assert.match(missingMarker.stderr, /Missing test home marker/, "the check must fail without a baseline marker");
  assert.equal(run("mark").status, 0, "mark must record the start of the tests");
  assert.equal(run("check").status, 0, "an untouched pre-existing home must pass");

  writeFileSync(config, "update_check = true\n");
  mkdirSync(risso);
  const changed = run("check");
  assert.equal(changed.status, 1, "writes to the default homes must fail the guard");
  assert.ok(changed.stderr.includes(`tests wrote to ${orca}:`) && changed.stderr.includes(config),
    "the guard must report writes inside an existing .orca home");
  assert.ok(changed.stderr.includes(`tests wrote to ${risso}:`), "the guard must report a newly created .risso home");
});


test("the post-publish runbook uses the verifier's supported options", () => {
  const runbook = readFileSync(path.join(root, "docs", "release-process.md"), "utf8");
  const command = runbook.match(/node scripts\/release\/verify-published\.mjs[^`]+/)?.[0];
  assert.ok(command);
  assert.deepEqual(command.match(/--[a-z-]+/g), ["--version", "--repo"]);
  assert.match(runbook, /checks both npm names, `@blade-ai\/risso` and `@blade-ai\/orca`/);
  assert.match(runbook.split("### 8. Post-publish verification")[1], /`node scripts\/release\/verify-public-real-api\.mjs --version X\.Y\.Z`/);
});

test("the runbook lists all manual live checks before tagging", () => {
  const runbook = readFileSync(path.join(root, "docs", "release-process.md"), "utf8");
  const check = runbook.slice(runbook.indexOf("#### Run the live DeepSeek checks"), runbook.indexOf("#### Create and push the release tag"));
  assert.match(runbook, /#### Create and push the release tag\s+```sh\ngit tag -a/);
  assert.ok(check.includes('risso_bin="$PWD/target/release/risso"'));
  for (const [leg, flags] of [
    ["e2e", "--skip-build --orca-bin "],
    ["acp-daemon", ""],
    ["acp-surface", "--bin "],
    ["custom-agent", ""],
    ["server-approval-recovery", "--bin "],
    ["tui-approval-recovery", "--bin "],
  ]) {
    assert.ok(check.includes(`node scripts/release/real-api-${leg}.mjs ${flags}"$risso_bin"`), leg);
  }
  for (const prerequisite of ["cargo build --release --locked --bin risso", "RISSO_API_KEY", "Python 3",
    "`cargo run -p orca-provider --example summary_render_realapi`",
    "`cargo run -p orca-provider --example vision_realapi`",
    "`cargo run -p orca-runtime --example goal_mode_realapi -- --max-budget 0.02`",
    "`mktemp -d`", "`ORCA_HOME`", "skip separate runs"]) {
    assert.ok(check.includes(prerequisite), prerequisite);
  }
});

test("runtime contract runs the release harness and code-mode tests", () => {
  const commands = runtimeWorkflow.replace(/\\\r?\n/g, " ").split(/\r?\n/);
  const release = commands.find((line) => line.includes("node --test --test-concurrency=1"))?.trim().split(/\s+/);
  const python = commands.find((line) => line.includes("python3 -m unittest scripts/eval/test_repo_task.py"))?.trim().split(/\s+/);
  for (const command of [release, python]) {
    assert.deepEqual(command?.slice(0, 5), ["env", "-i", 'PATH="$PATH"', 'HOME="$scratch/home"', 'TMPDIR="$scratch/tmp"']);
  }
  for (const setting of ["npm_config_offline=true", "npm_config_registry=http://127.0.0.1:1/", 'npm_config_prefix="$scratch/prefix"', 'npm_config_cache="$scratch/cache"']) {
    assert.ok(release.includes(setting), setting);
  }
  for (const file of [
    "scripts/release/test-real-api-environment.mjs",
    "scripts/release/test-real-api-e2e.mjs",
    "scripts/release/test-real-api-acp-surface.mjs",
    "scripts/release/test-real-api-server-approval-recovery.mjs",
    "scripts/release/test-real-api-tui-approval-recovery.mjs",
    "scripts/release/test-stage-npm.mjs",
  ]) {
    assert.ok(release.includes(file), file);
  }
  for (const file of ["scripts/eval/code_mode/test_expected.py", "scripts/eval/code_mode/test_run.py"]) {
    assert.ok(python.includes(file), file);
  }
});

test("runtime contract uses fail-closed nextest filters for its named Rust gates", () => {
  const commands = runtimeWorkflow.split(/\r?\n/).map((line) => line.trim());
  for (const [packageName, name] of [
    ["orca-tui", "surface_boundary_tests::runtime_surface_contract_user_actions_are_exactly_classified_with_required_recovery_variants"],
    ["orca-runtime", "runtime_surface::commit::tests::generation_stop_terminal_mapping_preserves_not_started_reasons"],
    ["orca-runtime", "runtime_host::tests::surface_goal_terminal_checkpoint_failure_recovers_exact_verified_batch"],
  ]) {
    const serial = packageName === "orca-runtime" ? " --test-threads=1" : "";
    const command = `cargo nextest run -p ${packageName} --lib --locked --no-tests=fail --retries 0${serial} -E 'test(=${name})'`;
    assert.ok(commands.includes(command), `runtime contract must fail on an empty selection for the exact filter ${name}`);
  }
});

test("runtime contract isolates heavy runtime integration suites in nextest instead of rerunning them", () => {
  assert.doesNotMatch(runtimeWorkflow, /Rerun runtime host contracts serially/);
  assert.doesNotMatch(runtimeWorkflow, /Rerun integration contracts serially/);
});

test("site, Pages, and release verification have no Cargo test name filters", () => {
  for (const [name, source] of [
    ["site-check.yml", readFileSync(path.join(root, ".github", "workflows", "site-check.yml"), "utf8")],
    ["pages.yml", readFileSync(path.join(root, ".github", "workflows", "pages.yml"), "utf8")],
    ["verify-release.yml", verifyWorkflow],
  ]) {
    assert.doesNotMatch(source, /\bcargo\s+(?:test|nextest)\b/,
      `${name} must not contain a Cargo test command with an unchecked selection`);
  }
});

test("TUI E2E runs the e2e and interface binaries by target, fails on an empty selection and has no name filter", () => {
  // `--test <target>` fails the build when the target does not exist, and `--no-tests=fail` makes a run that
  // selects no test an error too, so the selection cannot be empty (the runtime contract's own gates do the same).
  const commands = tuiWorkflow
    .split(/\r?\n/)
    .map((line) => line.trim().replace(/^run:\s*/, ""))
    .filter((line) => /\bcargo\s+(?:test|nextest)\b/.test(line));
  assert.deepEqual(commands, ["cargo nextest run --test e2e --test interface --locked --no-tests=fail --retries 0"],
    "tui-e2e.yml must run exactly the e2e and interface binaries, fail on an empty selection, allow no retries and use no name filter");
});

test("runtime contract watches the workflows and other inputs its gates read", () => {
  const triggers = runtimeWorkflow.match(/  pull_request:\r?\n([\s\S]*?)\r?\n  push:\r?\n([\s\S]*?)\r?\n\r?\npermissions:/);
  assert.ok(triggers, "runtime contract needs both PR and main-push path filters");
  for (const [trigger, block] of [["PR", triggers[1]], ["push", triggers[2]]]) {
    for (const file of [
      ".github/", "**/Cargo.toml",
      "docs/release-process.md", "npm/platform-package.json", "README.md", "LICENSE", ".gitignore",
      "docs/superpowers/specs/2026-07-28-native-windows-platform-foundation.manifest.json",
      "docs/superpowers/specs/2026-07-21-runtime-owned-typed-surface-contract-design.md",
      "site/", "docs/releases/", "docs/public-cli-manifest.json", ".cargo/", "examples/",
    ]) {
      const pattern = file.endsWith("/") ? `"${file}**"` : `"${file}"`;
      assert.ok(block.includes(pattern), `${trigger} must run the contract when ${file} changes`);
    }
  }
});

test("runtime contract runs the cross-platform PowerShell installer fixture", () => {
  const nodeContracts = runtimeWorkflow.split("- name: Validate repository adapters and hygiene")[1]?.split("- name:")[0];
  assert.match(nodeContracts ?? "", /node --test [^\r\n]*\btests\/install_ps1_http_contract\.test\.mjs\b/,
    "Linux must run the PowerShell installer HTTP fixture self-test");
});

test("runtime contract runs the capability suite with isolated home and temp directories", () => {
  const offline = runtimeWorkflow.split("- name: Run offline release and eval fixture tests")[1]?.split("- name:")[0];
  assert.ok(offline, "the offline fixture step must exist");
  const command = offline.replace(/\\\r?\n/g, " ").split(/\r?\n/)
    .find((line) => line.includes("unittest discover -s scripts/eval/capability/tests"));
  assert.deepEqual(command?.trim().split(/\s+/), [
    "env", "-i", 'PATH="$PATH"', 'HOME="$scratch/home"', 'TMPDIR="$scratch/tmp"',
    "python3", "-B", "-m", "unittest", "discover", "-s", "scripts/eval/capability/tests", "-v",
  ], "the offline fixture step must run capability tests with env -i and scratch paths");
});

test("runtime contract checks both default homes for test writes across all shards", () => {
  const shards = runtimeWorkflow.split(/\r?\n  linux-(?:checks|runtime|tui-and-root):/);
  assert.equal(shards.length, 4, "runtime contract must define all 3 Linux test shards");
  for (const [name, rawShard] of [
    ["linux-checks", shards[1]],
    ["linux-runtime", shards[2]],
    ["linux-tui-and-root", shards[3].split(/\r?\n  linux-full:/)[0]],
  ]) {
    const check = rawShard.split("- name: Check that tests left both default homes alone")[1];
    assert.ok(check, `${name} must check the default homes`);
    assert.match(rawShard, /Mark the start of the test steps\r?\n\s+run: touch "\$RUNNER_TEMP\/orca-home-marker"/);
    assert.match(check, /marker="\$RUNNER_TEMP\/orca-home-marker"/);
    assert.match(check, /if \[ ! -f "\$marker" \]; then\r?\n[^\n]+\r?\n\s+exit 1/);
    assert.match(check, /if: \$\{\{ always\(\) \}\}/);
    assert.match(check, /for dir in "\$HOME\/\.orca" "\$HOME\/\.risso"; do/);
    assert.match(check, /find "\$dir" -newer "\$marker" -print -quit/);
    assert.match(check, /exit 1/);
  }
});

test("TUI e2e requires both default home markers before checking for writes", () => {
  const check = tuiWorkflow.split("- name: Check the run left both default homes alone")[1];
  assert.ok(check, "the TUI e2e suite must check both homes");
  assert.match(tuiWorkflow, /run: touch "\$RUNNER_TEMP\/orca-home-before" "\$RUNNER_TEMP\/risso-home-before"/);
  assert.match(check, /if: always\(\)/);
  assert.match(check, /for product in orca risso; do/);
  assert.match(check, /marker="\$RUNNER_TEMP\/\$product-home-before"/);
  assert.match(check, /dir="\$HOME\/\.\$product"/);
  assert.match(check, /if \[ ! -f "\$marker" \]; then\r?\n[^\n]+\r?\n\s+failed=1/);
  assert.match(check, /find "\$dir" -newer "\$marker" -print -quit/);
  assert.match(check, /exit "\$failed"/);
});

#!/usr/bin/env node

import { spawn } from "node:child_process";
import { existsSync, realpathSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// The release smoke runs through npm's `.bin` link with
// `--preserve-symlinks-main`. Resolve the launcher itself before finding its
// sibling module, package root, or platform dependencies.
const filename = realpathSync(fileURLToPath(import.meta.url));
const binDir = path.dirname(filename);
const packageRoot = path.dirname(binDir);
const require = createRequire(filename);
const { signalDispositions } = await import(pathToFileURL(path.join(binDir, "signals.js")).href);

const TARGETS = {
  "darwin:arm64": {
    packageName: "@blade-ai/risso-darwin-arm64",
    targetTriple: "aarch64-apple-darwin",
    binaryName: "risso"
  },
  "darwin:x64": {
    packageName: "@blade-ai/risso-darwin-x64",
    targetTriple: "x86_64-apple-darwin",
    binaryName: "risso"
  },
  "linux:arm64": {
    packageName: "@blade-ai/risso-linux-arm64",
    targetTriple: "aarch64-unknown-linux-gnu",
    binaryName: "risso"
  },
  "linux:x64": {
    packageName: "@blade-ai/risso-linux-x64",
    targetTriple: "x86_64-unknown-linux-gnu",
    binaryName: "risso"
  },
  "win32:arm64": {
    packageName: "@blade-ai/risso-win32-arm64",
    targetTriple: "aarch64-pc-windows-msvc",
    binaryName: "risso.exe"
  },
  "win32:x64": {
    packageName: "@blade-ai/risso-win32-x64",
    targetTriple: "x86_64-pc-windows-msvc",
    binaryName: "risso.exe"
  }
};

const target = TARGETS[`${process.platform}:${process.arch}`];
if (!target) {
  throw new Error(`Unsupported platform: ${process.platform} (${process.arch})`);
}

function findExecutable() {
  let vendorRoot;
  try {
    const packageJsonPath = require.resolve(`${target.packageName}/package.json`);
    vendorRoot = path.join(path.dirname(packageJsonPath), "vendor");
  } catch {
    vendorRoot = path.join(packageRoot, "vendor");
  }

  const executable = path.join(vendorRoot, target.targetTriple, "bin", target.binaryName);
  if (existsSync(executable)) {
    return executable;
  }

  throw new Error(
    `Missing optional dependency ${target.packageName}. Reinstall with: npm install -g @blade-ai/risso`
  );
}

const binaryPath = findExecutable();
const nodePath = process.env.RISSO_NODE_PATH || process.env.ORCA_NODE_PATH || process.execPath;
const env = {
  ...process.env,
  RISSO_MANAGED_BY_NPM: "1",
  RISSO_MANAGED_PACKAGE_ROOT: packageRoot,
  RISSO_NODE_PATH: nodePath,
  ORCA_MANAGED_BY_NPM: "1",
  ORCA_MANAGED_PACKAGE_ROOT: packageRoot,
  ORCA_NODE_PATH: nodePath
};

// Register before spawn: a fast child can announce readiness while spawn is
// still returning. SIGINT must never take Node's default exit path in that gap.
let child;
const pendingSignals = new Set();
const dispositions = signalDispositions(process.platform);
const handledSignals = Object.keys(dispositions);
const forwardSignal = (signal) => {
  if (!child) {
    pendingSignals.add(signal);
  } else if (!child.killed) {
    child.kill(signal);
  }
};

for (const signal of handledSignals) {
  process.on(signal, dispositions[signal] === "forward" ? () => forwardSignal(signal) : () => {});
}

child = spawn(binaryPath, process.argv.slice(2), {
  stdio: "inherit",
  env
});
child.on("error", (error) => {
  console.error(error);
  process.exit(1);
});
for (const signal of pendingSignals) forwardSignal(signal);
pendingSignals.clear();

const result = await new Promise((resolve) => {
  child.on("exit", (code, signal) => {
    if (signal) {
      resolve({ type: "signal", signal });
    } else {
      resolve({ type: "code", exitCode: code ?? 1 });
    }
  });
});

if (result.type === "signal") {
  for (const signal of handledSignals) {
    process.removeAllListeners(signal);
  }
  process.kill(process.pid, result.signal);
} else {
  process.exit(result.exitCode);
}

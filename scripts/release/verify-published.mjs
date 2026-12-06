#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

const TARGETS = [
  ["darwin-arm64", "aarch64-apple-darwin", "risso", "tar.gz"],
  ["darwin-x64", "x86_64-apple-darwin", "risso", "tar.gz"],
  ["linux-arm64", "aarch64-unknown-linux-gnu", "risso", "tar.gz"],
  ["linux-x64", "x86_64-unknown-linux-gnu", "risso", "tar.gz"],
  ["win32-arm64", "aarch64-pc-windows-msvc", "risso.exe", "zip", ["risso-windows-runner.exe", "risso-windows-sandbox-setup.exe"]],
  ["win32-x64", "x86_64-pc-windows-msvc", "risso.exe", "zip", ["risso-windows-runner.exe", "risso-windows-sandbox-setup.exe"]],
];

function parseArgs(argv) {
  // npm can take over ten minutes after a publish to serve every version to
  // `npm view`, `npm pack`, and `npm install` alike, so wait up to 15 minutes.
  const args = { version: null, repo: "echoVic/risso", packageName: "@blade-ai/risso", bin: "risso", retries: 60, retryDelayMs: 15000 };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--version") args.version = argv[++index];
    else if (arg === "--repo") args.repo = argv[++index];
    else if (arg === "--package") args.packageName = argv[++index];
    else if (arg === "--bin") args.bin = argv[++index];
    else if (arg === "--retries") args.retries = Number.parseInt(argv[++index], 10);
    else if (arg === "--retry-delay-ms") args.retryDelayMs = Number.parseInt(argv[++index], 10);
    else throw new Error(`Unknown argument: ${arg}`);
  }
  if (!args.version) throw new Error("Missing --version");
  if (!Number.isInteger(args.retries) || args.retries < 1) throw new Error("--retries must be a positive integer");
  if (!Number.isInteger(args.retryDelayMs) || args.retryDelayMs < 0) throw new Error("--retry-delay-ms must be a non-negative integer");
  return args;
}

function run(command, args, options = {}) {
  return execFileSync(command, args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], ...options }).trim();
}

function json(command, args, label, options) {
  const output = run(command, args, options);
  try { return JSON.parse(output); } catch (error) { throw new Error(`Unable to parse ${label} JSON: ${error.message}\n${output}`); }
}

function digest(filePath, algorithm = "sha256", encoding = "hex") {
  return createHash(algorithm).update(readFileSync(filePath)).digest(encoding);
}

async function retry(label, args, operation) {
  let lastError;
  for (let attempt = 1; attempt <= args.retries; attempt += 1) {
    try { return operation(); } catch (error) {
      lastError = error;
      if (attempt === args.retries) break;
      console.log(`${label}: attempt ${attempt}/${args.retries} failed: ${error.message}`);
      await new Promise((resolve) => setTimeout(resolve, args.retryDelayMs));
    }
  }
  throw lastError;
}

function extract(archive, destination, extension) {
  mkdirSync(destination, { recursive: true });
  if (extension === "zip") run("unzip", ["-q", archive, "-d", destination]);
  else run("tar", ["-xzf", archive, "-C", destination]);
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const version = args.version.replace(/^v/, "");
  const tag = `v${version}`;
  const tempDir = mkdtempSync(path.join(os.tmpdir(), "orca-verify-published-"));
  try {
    const release = await retry("GitHub Release verification", args, () => json("gh", ["release", "view", tag, "--repo", args.repo, "--json", "tagName,url,isDraft,isPrerelease,assets"], "GitHub Release"));
    if (release.tagName !== tag || release.isDraft || release.isPrerelease !== version.includes("-")) {
      throw new Error(`GitHub Release ${tag} has the wrong tag, draft, or prerelease state`);
    }
    const tagSha = run("gh", ["api", `repos/${args.repo}/commits/${tag}`, "--jq", ".sha"]);
    // The release job already required the tag to be main's head. Main may
    // gain commits before this check runs or is rerun, so here the tag only
    // has to be in main's history.
    const relation = run("gh", ["api", `repos/${args.repo}/compare/${tagSha}...main`, "--jq", ".status"]);
    if (relation !== "identical" && relation !== "ahead") throw new Error(`Release tag target ${tagSha} is not in the history of main (${relation})`);

    const archives = TARGETS.flatMap(([, triple, , extension]) =>
      ["risso", "orca"].map((name) => `${name}-${triple}.${extension}`));
    const packages = [
      ...TARGETS.map(([suffix]) => ["@blade-ai/risso", `${version}-${suffix}`]),
      ["@blade-ai/risso", version],
      ["@blade-ai/orca", version],
    ];
    const expectedAssets = [
      ...archives.flatMap((name) => [name, `${name}.sha256`]),
      ...packages.map(([name, packageVersion]) => `${name.slice(1).replace("/", "-")}-${packageVersion}.tgz`),
    ];
    const assetNames = new Set((release.assets ?? []).map((asset) => asset.name));
    for (const name of expectedAssets) if (!assetNames.has(name)) throw new Error(`GitHub Release missing asset ${name}`);
    run("gh", ["release", "download", tag, "--repo", args.repo, "--dir", tempDir]);
    for (const name of archives) {
      const archive = path.join(tempDir, name);
      const checksum = readFileSync(`${archive}.sha256`, "utf8").trim().split(/\s+/)[0];
      if (checksum !== digest(archive)) throw new Error(`Checksum failure for ${path.basename(archive)}`);
    }

    const npmDir = path.join(tempDir, "npm");
    mkdirSync(npmDir);
    const packed = new Map();
    for (const [packageName, packageVersion] of packages) {
      const spec = `${packageName}@${packageVersion}`;
      const metadata = await retry(`npm metadata ${spec}`, args, () => json("npm", ["view", spec, "--json"], `npm metadata ${spec}`));
      if (metadata.name !== packageName || metadata.version !== packageVersion) throw new Error(`npm version mismatch for ${spec}`);
      if (!metadata.dist?.integrity?.startsWith("sha512-")) throw new Error(`npm registry integrity missing for ${spec}`);
      if (packageName === "@blade-ai/risso" && packageVersion === version) {
        const expectedAliases = Object.fromEntries(TARGETS.map(([alias]) => [`@blade-ai/risso-${alias}`, `npm:@blade-ai/risso@${version}-${alias}`]));
        // The registry does not keep key order (it returns keys by length, then bytes), so compare as a map.
        const aliases = metadata.optionalDependencies ?? {};
        const sameAliases = Object.keys(aliases).length === Object.keys(expectedAliases).length
          && Object.entries(expectedAliases).every(([alias, target]) => aliases[alias] === target);
        if (!sameAliases) throw new Error(`wrong optional-dependency aliases for ${spec}`);
      }
      if (packageName === "@blade-ai/orca" && metadata.dependencies?.["@blade-ai/risso"] !== version) {
        throw new Error(`wrong Risso dependency pin for ${spec}`);
      }
      const fileName = await retry(`npm pack ${spec}`, args, () => run("npm", ["pack", spec, "--pack-destination", npmDir]));
      const tarball = path.join(npmDir, fileName.split(/\r?\n/).at(-1));
      const actualIntegrity = `sha512-${digest(tarball, "sha512", "base64")}`;
      if (actualIntegrity !== metadata.dist.integrity) throw new Error(`registry integrity mismatch for ${spec}`);
      const releaseTarball = path.join(tempDir, path.basename(tarball));
      if (!existsSync(releaseTarball) || digest(releaseTarball) !== digest(tarball)) {
        throw new Error(`GitHub/npm tarball mismatch for ${spec}`);
      }
      packed.set(spec, tarball);
    }

    for (const [suffix, triple, binaryName, extension, helpers = []] of TARGETS) {
      const releaseExtract = path.join(tempDir, `release-${suffix}`);
      const legacyExtract = path.join(tempDir, `legacy-${suffix}`);
      const npmExtract = path.join(tempDir, `npm-${suffix}`);
      extract(path.join(tempDir, `risso-${triple}.${extension}`), releaseExtract, extension);
      extract(path.join(tempDir, `orca-${triple}.${extension}`), legacyExtract, extension);
      extract(packed.get(`@blade-ai/risso@${version}-${suffix}`), npmExtract, "tar.gz");
      for (const member of [binaryName, ...helpers, "LICENSE"]) {
        const releaseFile = path.join(releaseExtract, member);
        const legacyFile = path.join(legacyExtract, member.replace(/^risso/, "orca"));
        if (!existsSync(releaseFile) || !existsSync(legacyFile) || digest(releaseFile) !== digest(legacyFile)) {
          throw new Error(`Risso/Orca archive member mismatch for ${triple}: ${member}`);
        }
        if (member === "LICENSE") continue;
        const npmFile = path.join(npmExtract, "package", "vendor", triple, "bin", member);
        const kind = member === binaryName ? "binary" : "helper";
        if (!existsSync(npmFile) || digest(releaseFile) !== digest(npmFile)) {
          throw new Error(`package/archive ${kind} mismatch for ${triple}: ${member}`);
        }
      }
    }

    const smokePackages = new Map([[args.packageName, args.bin]]);
    for (const bin of ["risso", "orca"]) {
      const packageName = `@blade-ai/${bin}`;
      if (!smokePackages.has(packageName)) smokePackages.set(packageName, bin);
    }
    for (const [packageName, bin] of smokePackages) {
      const installDir = path.join(tempDir, `install-${bin}`);
      mkdirSync(installDir);
      writeFileSync(path.join(installDir, "package.json"), '{"private":true}\n');
      const spec = `${packageName}@${version}`;
      await retry(`npm install ${spec}`, args, () => {
        rmSync(path.join(installDir, "node_modules"), { recursive: true, force: true });
        rmSync(path.join(installDir, "package-lock.json"), { force: true });
        run("npm", ["install", "--ignore-scripts", "--save-exact", "--prefer-online", spec], { cwd: installDir });
        const installed = JSON.parse(readFileSync(path.join(installDir, "node_modules", packageName, "package.json"), "utf8"));
        if (installed.version !== version) throw new Error(`clean install resolved ${installed.version}, expected ${version}`);
        const smoke = run(path.join(installDir, "node_modules", ".bin", bin), ["--version"], { cwd: installDir });
        if (smoke !== `risso ${version}`) throw new Error(`Unexpected ${bin} version output: ${smoke}`);
      });
    }
    console.log(`Published release verified: ${tag} ${tagSha}`);
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
}

main().catch((error) => { console.error(error); process.exit(1); });

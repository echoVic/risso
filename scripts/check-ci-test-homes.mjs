import { lstatSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";

const { RUNNER_TEMP, USERPROFILE } = process.env;
const mode = process.argv[2];
if (!RUNNER_TEMP || !USERPROFILE || !["mark", "check"].includes(mode)) {
  throw new Error("Set RUNNER_TEMP and USERPROFILE and pass mark or check");
}
const marker = path.join(RUNNER_TEMP, "orca-home-marker");
const homes = [".orca", ".risso"].map((name) => path.join(USERPROFILE, name));
const entry = (file) => lstatSync(file, { throwIfNoEntry: false });

function* writesSince(file, since) {
  const info = entry(file);
  if (!info) return;
  if (Math.max(info.mtimeMs, info.ctimeMs, info.birthtimeMs) >= since) yield file;
  // lstat leaves symlink and junction targets outside this scan.
  if (info.isDirectory()) {
    for (const name of readdirSync(file)) yield* writesSince(path.join(file, name), since);
  }
}

if (mode === "mark") {
  const before = { since: Date.now(), present: homes.filter((home) => entry(home)) };
  writeFileSync(marker, JSON.stringify(before), { flag: "wx" });
  console.log(`Marked the start of the tests at ${marker}`);
} else {
  if (!entry(marker)) throw new Error(`Missing test home marker at ${marker}`);
  const { since, present } = JSON.parse(readFileSync(marker, "utf8"));
  for (const home of homes) {
    const written = [];
    if (!present.includes(home) && entry(home)) {
      written.push(home);
    } else {
      for (const file of writesSince(home, since)) {
        written.push(file);
        if (written.length === 50) break;
      }
    }
    if (written.length) {
      console.error(`tests wrote to ${home}:\n${written.join("\n")}`);
      process.exitCode = 1;
    }
  }
  if (!process.exitCode) console.log("Checked both default homes for test writes");
}

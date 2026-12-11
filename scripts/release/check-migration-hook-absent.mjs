import { readFileSync } from "node:fs";

const binaryPath = process.argv[2];
const hookSuffix = Buffer.from("TEST_MIGRATION_PROCESS_TABLE", "ascii");

if (!binaryPath) {
  console.error("usage: node scripts/release/check-migration-hook-absent.mjs <release-binary>");
  process.exitCode = 1;
} else if (readFileSync(binaryPath).includes(hookSuffix)) {
  console.error(`release binary contains the migration test hook string: ${binaryPath}`);
  process.exitCode = 1;
} else {
  console.log(`Release migration test hook absent: ${binaryPath}`);
}

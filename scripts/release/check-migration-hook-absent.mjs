import { readFileSync } from "node:fs";

const binaryPath = process.argv[2];
const forbiddenStrings = [
  ["the migration test hook string", "TEST_MIGRATION_PROCESS_TABLE"],
  ["the test-only DeepSeek origin name", "RISSO_TEST_DEEPSEEK_WEB_ORIGIN"],
  ["the test-only Brave origin name", "RISSO_TEST_BRAVE_ORIGIN"],
  ["the test-only Exa origin name", "RISSO_TEST_EXA_ORIGIN"],
].map(([description, value]) => ({
  description,
  suffix: Buffer.from(value, "ascii"),
}));

if (!binaryPath) {
  console.error("usage: node scripts/release/check-migration-hook-absent.mjs <release-binary>");
  process.exitCode = 1;
} else {
  const binary = readFileSync(binaryPath);
  const forbidden = forbiddenStrings.find(({ suffix }) => binary.includes(suffix));
  if (forbidden) {
    console.error(`release binary contains ${forbidden.description}: ${binaryPath}`);
    process.exitCode = 1;
  } else {
    console.log(`Release migration and test-only service hooks absent: ${binaryPath}`);
  }
}

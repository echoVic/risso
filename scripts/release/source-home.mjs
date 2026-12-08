import { lstatSync, readFileSync, realpathSync, statSync } from "node:fs";
import os from "node:os";
import path from "node:path";

export function sourceHome(account = os.homedir(), env = process.env) {
  const override = env.RISSO_HOME ?? env.ORCA_HOME;
  if (override?.trim()) return override;
  const current = path.join(account, ".risso");
  const legacy = path.join(account, ".orca");
  const isFile = (name) => statSync(path.join(current, name), { throwIfNoEntry: false })?.isFile();
  if (statSync(current, { throwIfNoEntry: false })?.isDirectory()
      && (isFile(".risso-home") || isFile("migrated-from-orca.json"))) return current;
  const legacyMeta = lstatSync(legacy, { throwIfNoEntry: false });
  if (statSync(legacy, { throwIfNoEntry: false })?.isDirectory()) {
    if (!legacyMeta.isSymbolicLink()) return legacy;
    try {
      if (!statSync(current, { throwIfNoEntry: false })?.isDirectory()
          || realpathSync(legacy) !== realpathSync(current)) return legacy;
    } catch {}
  }
  return current;
}

export function sourceApiKey(env = process.env, account = os.homedir(), names = ["RISSO_API_KEY", "ORCA_API_KEY", "DEEPSEEK_API_KEY"]) {
  for (const name of names) {
    if (env[name]?.trim()) return env[name];
  }
  try {
    const key = JSON.parse(readFileSync(path.join(sourceHome(account, env), "auth.json"), "utf8"))?.DEEPSEEK_API_KEY;
    if (typeof key === "string" && key.trim()) return key;
  } catch (error) {
    if (error.code !== "ENOENT" && error.code !== "ENOTDIR") throw error;
  }
}

// Fixture children receive their product settings explicitly. Keep harness controls
// such as ORCA_RELEASE_FAKE_SCENARIO while removing inherited Risso overrides.
export function withoutRissoSettings(env = process.env) {
  return Object.fromEntries(Object.entries(env).filter(([name]) => !name.startsWith("RISSO_") && name !== "NODE_OPTIONS"));
}

export function withoutProviderSettings(env = process.env) {
  const names = new Set([
    "ORCA_API_KEY", "ORCA_BASE_URL", "ORCA_MODEL", "ORCA_REASONING_EFFORT", "ORCA_HOME",
    "DEEPSEEK_API_KEY", "DEEPSEEK_BASE_URL", "DEEPSEEK_MODEL", "DEEPSEEK_REASONING_EFFORT",
  ]);
  return Object.fromEntries(Object.entries(withoutRissoSettings(env)).filter(([name]) => !names.has(name)));
}

export function realApiEnv(home, key) {
  return {
    ...withoutProviderSettings(),
    RISSO_HOME: home,
    ORCA_HOME: home,
    ...(key ? { RISSO_API_KEY: key, ORCA_API_KEY: key } : {}),
  };
}

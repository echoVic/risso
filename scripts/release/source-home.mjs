import { lstatSync, realpathSync, statSync } from "node:fs";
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

import { existsSync, statSync } from "node:fs";
import os from "node:os";
import path from "node:path";

export function sourceHome() {
  const override = process.env.RISSO_HOME ?? process.env.ORCA_HOME;
  if (override?.trim()) return override;
  const account = os.homedir();
  const current = path.join(account, ".risso");
  const legacy = path.join(account, ".orca");
  if (!existsSync(current) && statSync(legacy, { throwIfNoEntry: false })?.isDirectory()) return legacy;
  return current;
}

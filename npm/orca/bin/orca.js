#!/usr/bin/env node
// Orca is now Risso. Run Risso's launcher and tell it how it was started.
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const require = createRequire(import.meta.url);
process.env.RISSO_INVOKED_AS = "orca";
process.env.RISSO_NPM_BRIDGE = "1";
await import(pathToFileURL(require.resolve("@blade-ai/risso/bin/risso.js")).href);

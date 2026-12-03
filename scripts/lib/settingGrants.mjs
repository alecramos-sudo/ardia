import { chmodSync, existsSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const GUARDED_SETTINGS = ["cliControl", "allowJavaScriptFromAppleEvents"];
export const GRANTS_ACCOUNT = "settingGrants";
export const SCRATCH_SECRETS = "Connected Accounts.json";

const readJson = (text, what) => {
  try {
    return JSON.parse(text);
  } catch (error) {
    throw new Error(`${what} isn't JSON, so the seeded setting grants weren't written: ${error.message}`);
  }
};

export function grantSeededSettings(dataDir, settings = {}) {
  const granted = GUARDED_SETTINGS.filter((key) => settings?.[key] === true);
  if (!granted.length) return false;
  const file = join(dataDir, SCRATCH_SECRETS);
  const all = existsSync(file) ? readJson(readFileSync(file, "utf8"), file) : {};
  const grants = all[GRANTS_ACCOUNT] ? readJson(all[GRANTS_ACCOUNT], `${file}'s ${GRANTS_ACCOUNT}`) : {};
  for (const key of GUARDED_SETTINGS) grants[key] = grants[key] === true || granted.includes(key);
  all[GRANTS_ACCOUNT] = JSON.stringify(grants);
  const staged = `${file}.tmp`;
  writeFileSync(staged, JSON.stringify(all, null, 2));
  chmodSync(staged, 0o600);
  renameSync(staged, file);
  return true;
}

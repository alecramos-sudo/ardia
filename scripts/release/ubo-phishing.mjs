#!/usr/bin/env node
import { existsSync, readFileSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const PHISHING_LIST = "curben-phishing";

export function phishingListOn(assetsText) {
  const assets = JSON.parse(assetsText);
  const list = assets?.[PHISHING_LIST];
  return Boolean(list) && list.off !== true;
}

export function checkBundledUbo(extensionDir) {
  const path = join(extensionDir, "assets", "assets.json");
  let text;
  try {
    text = readFileSync(path, "utf8");
  } catch (error) {
    return `uBlock Origin has no ${path}: ${error.message}`;
  }
  try {
    return phishingListOn(text) ? null : `uBlock Origin's ${PHISHING_LIST} list is off by default in ${path}`;
  } catch (error) {
    return `uBlock Origin's ${path} isn't JSON: ${error.message}`;
  }
}

if (process.argv[1] && existsSync(process.argv[1]) && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  const [dir] = process.argv.slice(2);
  if (!dir || dir === "--help" || dir === "-h") {
    console.log("usage: ubo-phishing.mjs <uBlock Origin extension folder>\nExits 1 unless its assets.json turns the phishing list on by default.");
    process.exit(dir ? 0 : 2);
  }
  const problem = checkBundledUbo(dir);
  if (problem) {
    console.error(problem);
    process.exit(1);
  }
}

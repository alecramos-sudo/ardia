import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import { dirname, resolve as resolvePath } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const SOURCE_ROOT = resolvePath(dirname(fileURLToPath(import.meta.url)), "src");
const CANDIDATE_SUFFIXES = [".ts", ".tsx", "/index.ts"];

function withSourceExtension(path) {
  if (existsSync(path) && /\.[cm]?[jt]sx?$/.test(path)) return null;
  const suffix = CANDIDATE_SUFFIXES.find((candidate) => existsSync(path + candidate));
  return suffix ? pathToFileURL(path + suffix).href : null;
}

registerHooks({
  resolve(specifier, context, nextResolve) {
    const parent = context.parentURL?.startsWith("file:") ? fileURLToPath(context.parentURL) : null;
    const target = specifier.startsWith("@/")
      ? resolvePath(SOURCE_ROOT, specifier.slice(2))
      : parent && specifier.startsWith(".")
        ? resolvePath(dirname(parent), specifier)
        : null;
    const resolved = target ? withSourceExtension(target) : null;
    return nextResolve(resolved ?? (target && specifier.startsWith("@/") ? pathToFileURL(target).href : specifier), context);
  },
});

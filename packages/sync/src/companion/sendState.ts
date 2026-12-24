import { pullSettled } from "../fileHealth.ts";
import type { LogFile, ScopeState } from "../scopeState.ts";
import { loaded, type CompanionState } from "./state.ts";
import { liveProfiles } from "./view.ts";
import { DAY_MS, SEND_LIFETIME_MS } from "./adapters.ts";

const APP = "app";
const SEND_KEY_KEPT_MS = SEND_LIFETIME_MS + DAY_MS;

export function forgetOldSends(c: CompanionState, now: number) {
  const sent = (c.sent ??= {});
  for (const [key, at] of Object.entries(sent)) if (now - at > SEND_KEY_KEPT_MS) delete sent[key];
  const published = c.publishedSends;
  if (published) for (const [key, at] of Object.entries(published)) if (now - at > SEND_KEY_KEPT_MS) delete published[key];
  return sent;
}

export function noteRecoveredSends(c: CompanionState, file: LogFile, now: number) {
  for (const op of file.ops) {
    if (op.k.startsWith("send:") && op.v !== null) (c.publishedSends ??= {})[op.k] = now;
  }
}

export type SendState = "published" | "queued" | "pendingRecovery" | "missing" | "missingSpace" | "oversized";

function recordPublication(state: ScopeState | undefined, key: string): "published" | "pendingRecovery" | undefined {
  if (!state) return;
  if (state.journal?.some((file) => file.ops.some((op) => op.k === key))) return "pendingRecovery";
  const record = state.records[key];
  if (!record || state.outbox.some((op) => op.k === key) || state.skippedOversized?.[key] === record.h) return;
  return "published";
}

export function companionSendPublished(input: { key: string; profile?: string }): { published: boolean; state: SendState } {
  const c = loaded();
  const key = `send:${input.key}`;
  if (c.publishedSends?.[key] !== undefined) return { published: true, state: "published" };
  const queued = c.sends.find((s) => s.key === key);
  if (queued) {
    const state = c.scopes[queued.scope];
    const publication = recordPublication(state, key);
    if (publication) return { published: publication === "published", state: publication };
    const record = state?.records[key];
    if (record && state?.skippedOversized?.[key] === record.h) {
      return { published: false, state: "oversized" };
    }
    const profileId = queued.scope.startsWith("p:") ? queued.scope.slice(2) : null;
    const appScope = c.scopes[APP];
    if (profileId && c.pulled[APP] && appScope && pullSettled(appScope) && !liveProfiles(appScope).has(profileId)) {
      return { published: false, state: "missingSpace" };
    }
    return { published: false, state: "queued" };
  }
  const scopes = Object.values(c.scopes);
  const publications = scopes.map((state) => recordPublication(state, key));
  if (publications.includes("published")) return { published: true, state: "published" };
  if (publications.includes("pendingRecovery")) return { published: false, state: "pendingRecovery" };
  if (scopes.some((state) => state.records[key])) return { published: false, state: "queued" };
  const app = c.scopes[APP];
  if (!c.pulled[APP] || !app?.joined || !pullSettled(app)) return { published: false, state: "pendingRecovery" };
  const profiles = liveProfiles(app);
  const destination = input.profile;
  for (const profile of destination && profiles.has(destination) ? [destination] : profiles.keys()) {
    const scope = `p:${profile}`;
    const state = c.scopes[scope];
    if (!c.pulled[scope] || !state?.joined || !pullSettled(state)) return { published: false, state: "pendingRecovery" };
  }
  return { published: false, state: "missing" };
}

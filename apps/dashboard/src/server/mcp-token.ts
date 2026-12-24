import { createHash, createHmac, timingSafeEqual } from "node:crypto";
import type { Viewer } from "./admin-gate";

const TOKEN_PREFIX = "ardia_mcp_";
const MAX_TTL_SECONDS = 90 * 86_400;
const MIN_TTL_SECONDS = 300;
const ADMIN_RECHECK_MS = 60_000;
const MAX_RECHECK_ENTRIES = 256;
const adminRecheck = new Map<string, { at: number; viewer: Viewer }>();

export type McpAuthResult =
  | { ok: true; email: string; method: "token" | "session" | "dev-bypass"; expiresAt?: number }
  | { ok: false; status: 401 | 403 | 503; error: string };

export type McpTokenPayload = {
  v: 2;
  sub: string;
  uid: string;
  scope: "ch:read";
  iat: number;
  exp: number;
};

function signingKey(secret: string): Buffer {
  return createHash("sha256").update(`ardia-dashboard-mcp-v1:${secret}`).digest();
}

export function mintSignedMcpToken(
  email: string,
  userId: string,
  ttlSeconds: number,
  secret: string,
  nowMs = Date.now(),
): { token: string; expiresAt: number } {
  if (!secret) throw new Error("Server signing secret is not configured");
  const normalizedEmail = email.trim().toLowerCase();
  if (!normalizedEmail || !normalizedEmail.includes("@")) throw new Error("Invalid admin email");
  const uid = userId.trim();
  if (!uid) throw new Error("Invalid admin user id");
  const ttl = Math.max(MIN_TTL_SECONDS, Math.min(MAX_TTL_SECONDS, Math.floor(ttlSeconds)));
  const iat = Math.floor(nowMs / 1000);
  const exp = iat + ttl;
  const payload: McpTokenPayload = { v: 2, sub: normalizedEmail, uid, scope: "ch:read", iat, exp };
  const encoded = Buffer.from(JSON.stringify(payload), "utf8").toString("base64url");
  const sig = createHmac("sha256", signingKey(secret)).update(encoded).digest("base64url");
  return { token: `${TOKEN_PREFIX}${encoded}.${sig}`, expiresAt: exp * 1000 };
}

export function verifySignedMcpToken(rawToken: string, secret: string, nowMs = Date.now()): McpTokenPayload | null {
  if (!secret || !rawToken.startsWith(TOKEN_PREFIX)) return null;
  const body = rawToken.slice(TOKEN_PREFIX.length);
  const dot = body.indexOf(".");
  if (dot <= 0 || dot !== body.lastIndexOf(".")) return null;
  const encoded = body.slice(0, dot);
  const providedSig = body.slice(dot + 1);
  if (!encoded || !providedSig) return null;
  const expectedSig = createHmac("sha256", signingKey(secret)).update(encoded).digest("base64url");
  const a = Buffer.from(providedSig, "utf8");
  const b = Buffer.from(expectedSig, "utf8");
  if (a.length !== b.length || !timingSafeEqual(a, b)) return null;
  try {
    const parsed = JSON.parse(Buffer.from(encoded, "base64url").toString("utf8")) as Partial<McpTokenPayload>;
    if (parsed.v !== 2 || parsed.scope !== "ch:read" || typeof parsed.sub !== "string" || !parsed.sub.includes("@")) return null;
    if (typeof parsed.uid !== "string" || !parsed.uid) return null;
    if (typeof parsed.exp !== "number" || typeof parsed.iat !== "number") return null;
    if (parsed.iat * 1000 > nowMs + 60_000) return null;
    if (parsed.exp * 1000 <= nowMs) return null;
    return parsed as McpTokenPayload;
  } catch {
    return null;
  }
}

async function currentAdminViewer(userId: string, lookup: (id: string) => Promise<Viewer>, nowMs: number): Promise<Viewer> {
  const cached = adminRecheck.get(userId);
  if (cached && nowMs - cached.at < ADMIN_RECHECK_MS) return cached.viewer;
  const viewer = await lookup(userId);
  adminRecheck.delete(userId);
  adminRecheck.set(userId, { at: nowMs, viewer });
  while (adminRecheck.size > MAX_RECHECK_ENTRIES) {
    const oldest = adminRecheck.keys().next().value;
    if (oldest === undefined) break;
    adminRecheck.delete(oldest);
  }
  return viewer;
}

export async function authorizeTokenHolder(
  payload: McpTokenPayload,
  lookup: (id: string) => Promise<Viewer>,
  nowMs = Date.now(),
): Promise<McpAuthResult> {
  let viewer: Viewer;
  try {
    viewer = await currentAdminViewer(payload.uid, lookup, nowMs);
  } catch {
    return { ok: false, status: 503, error: "Could not confirm admin access for this token right now" };
  }
  if (viewer.state !== "allowed" || viewer.email !== payload.sub) {
    return { ok: false, status: 403, error: "This admin MCP token no longer has admin access" };
  }
  return { ok: true, email: payload.sub, method: "token", expiresAt: payload.exp * 1000 };
}

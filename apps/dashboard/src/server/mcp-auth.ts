import { devAuthBypass, serverEnv } from "./env";
import { authorizeTokenHolder, mintSignedMcpToken, verifySignedMcpToken, type McpAuthResult, type McpTokenPayload } from "./mcp-token";

export type { McpAuthResult, McpTokenPayload };

function configuredSecret(): string {
  const secret = serverEnv("MCP_SIGNING_SECRET") ?? serverEnv("HEXCLAVE_SECRET_SERVER_KEY");
  if (secret) return secret;
  if (devAuthBypass()) return "ardia-local-dev-mcp-secret";
  return "";
}

export function mintMcpToken(email: string, userId: string, ttlSeconds: number, nowMs = Date.now()) {
  const secret = configuredSecret();
  if (!secret) throw new Error("Server signing secret is not configured");
  return mintSignedMcpToken(email, userId, ttlSeconds, secret, nowMs);
}

export function verifyMcpToken(rawToken: string, nowMs = Date.now()): McpTokenPayload | null {
  const secret = configuredSecret();
  if (!secret) return null;
  return verifySignedMcpToken(rawToken, secret, nowMs);
}

export async function authenticateMcpRequest(request: Request): Promise<McpAuthResult> {
  const auth = request.headers.get("authorization") ?? "";
  if (auth.toLowerCase().startsWith("bearer ")) {
    const token = auth.slice(7).trim();
    const verified = verifyMcpToken(token);
    if (!verified) return { ok: false, status: 401, error: "Invalid or expired admin MCP token" };
    const { viewerById } = await import("./auth");
    return authorizeTokenHolder(verified, viewerById);
  }
  if (devAuthBypass()) {
    return { ok: true, email: "dev-bypass@localhost", method: "dev-bypass" };
  }
  const { currentViewer } = await import("./auth");
  try {
    const viewer = await currentViewer();
    if (viewer.state === "allowed") return { ok: true, email: viewer.email, method: "session" };
    if (viewer.state === "denied") return { ok: false, status: 403, error: "Admin access required" };
    return { ok: false, status: 401, error: "Sign in or provide an Authorization: Bearer <token> header" };
  } catch {
    return { ok: false, status: 401, error: "Authentication required" };
  }
}

export const SUPPORTED_PROTOCOL_VERSIONS = ["2025-06-18", "2025-03-26", "2024-11-05"];
export const LATEST_PROTOCOL_VERSION = SUPPORTED_PROTOCOL_VERSIONS[0]!;
export const MAX_BATCH_MESSAGES = 16;
export const MAX_MCP_REQUEST_BYTES = 256 * 1024;
export const MAX_MCP_RESPONSE_BYTES = 8 * 1024 * 1024;
export const DEFAULT_DASHBOARD_ORIGIN = "https://dash.ardia.dev";

export type JsonRpcRequest = {
  jsonrpc: "2.0";
  id: string | number | null;
  method: string;
  params: Record<string, unknown>;
};

export type ClassifiedMessage =
  | { kind: "request"; request: JsonRpcRequest }
  | { kind: "notification" }
  | { kind: "response" }
  | { kind: "invalid"; id: string | number | null; message: string };

export function negotiateProtocolVersion(requested: unknown): string {
  return typeof requested === "string" && SUPPORTED_PROTOCOL_VERSIONS.includes(requested) ? requested : LATEST_PROTOCOL_VERSION;
}

export function unsupportedProtocolHeader(request: Request): string | null {
  const header = request.headers.get("mcp-protocol-version");
  if (!header || SUPPORTED_PROTOCOL_VERSIONS.includes(header)) return null;
  return `Unsupported MCP-Protocol-Version ${header}; supported: ${SUPPORTED_PROTOCOL_VERSIONS.join(", ")}`;
}

export function allowsBatching(request: Request): boolean {
  const header = request.headers.get("mcp-protocol-version");
  return header !== "2025-06-18";
}

export function isJsonContentType(request: Request): boolean {
  const header = request.headers.get("content-type");
  if (!header) return false;
  const mediaType = header.split(";")[0]?.trim().toLowerCase();
  return mediaType === "application/json";
}

function normalizeOrigin(value: string): string | null {
  try {
    const url = new URL(value.trim());
    if (url.protocol !== "https:" && url.protocol !== "http:") return null;
    if (url.origin === "null") return null;
    return url.origin;
  } catch {
    return null;
  }
}

export function buildAllowedOrigins(configured: { allowedOrigins?: string; dashboardUrl?: string; devRequestUrl?: string; isDev?: boolean }): Set<string> {
  const allowed = new Set<string>();
  const rawList = [configured.allowedOrigins ?? "", configured.dashboardUrl ?? DEFAULT_DASHBOARD_ORIGIN]
    .join(",")
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean);
  for (const item of rawList) {
    const normalized = normalizeOrigin(item);
    if (normalized) allowed.add(normalized);
  }
  if (configured.isDev && configured.devRequestUrl) {
    try {
      const reqUrl = new URL(configured.devRequestUrl);
      if (reqUrl.hostname === "localhost" || reqUrl.hostname === "127.0.0.1" || reqUrl.hostname === "[::1]") {
        allowed.add(reqUrl.origin);
      }
    } catch {
      return allowed;
    }
  }
  return allowed;
}

export function originAllowed(request: Request, allowedOrigins: Iterable<string> = [DEFAULT_DASHBOARD_ORIGIN]): boolean {
  const origin = request.headers.get("origin");
  if (!origin) return true;
  const normalized = normalizeOrigin(origin);
  if (!normalized) return false;
  const allowSet = allowedOrigins instanceof Set ? allowedOrigins : new Set(Array.from(allowedOrigins, (v) => normalizeOrigin(v)).filter((v): v is string => Boolean(v)));
  return allowSet.has(normalized);
}

function validId(id: unknown): id is string | number | null {
  return id === null || typeof id === "string" || (typeof id === "number" && Number.isFinite(id));
}

function validErrorObject(error: unknown): boolean {
  if (typeof error !== "object" || error === null || Array.isArray(error)) return false;
  const candidate = error as Record<string, unknown>;
  return typeof candidate.code === "number" && Number.isInteger(candidate.code) && typeof candidate.message === "string";
}

export function classifyMessage(raw: unknown): ClassifiedMessage {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return { kind: "invalid", id: null, message: "Invalid Request: expected a JSON-RPC 2.0 object" };
  }
  const message = raw as Record<string, unknown>;
  const hasId = "id" in message && message.id !== undefined;
  const id = validId(message.id) ? message.id : null;
  if (message.jsonrpc !== "2.0") return { kind: "invalid", id, message: 'Invalid Request: jsonrpc must be "2.0"' };
  if (typeof message.method !== "string") {
    const hasResult = "result" in message;
    const hasError = "error" in message;
    if (hasResult || hasError) {
      if (!hasId || !validId(message.id)) {
        return { kind: "invalid", id: null, message: "Invalid Request: response id must be a string, number, or null" };
      }
      if (hasResult && hasError) {
        return { kind: "invalid", id, message: "Invalid Request: response cannot contain both result and error" };
      }
      if (hasError && !validErrorObject(message.error)) {
        return { kind: "invalid", id, message: "Invalid Request: response error must include integer code and string message" };
      }
      return { kind: "response" };
    }
    return { kind: "invalid", id, message: "Invalid Request: method must be a string" };
  }
  if ("result" in message || "error" in message) {
    return { kind: "invalid", id: hasId ? id : null, message: "Invalid Request: message cannot combine method with result or error" };
  }
  const params = message.params;
  if (params !== undefined && (typeof params !== "object" || params === null)) {
    return { kind: "invalid", id: hasId ? id : null, message: "Invalid Request: params must be an object or array" };
  }
  if (!hasId) return { kind: "notification" };
  if (!validId(message.id) || message.id === null) return { kind: "invalid", id: null, message: "Invalid Request: request id must be a string or number" };
  return {
    kind: "request",
    request: { jsonrpc: "2.0", id: message.id, method: message.method, params: (params ?? {}) as Record<string, unknown> },
  };
}

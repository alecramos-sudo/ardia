const MAX_SQL_LENGTH = 32_768;

const ALLOWED_STARTS = new Set(["SELECT", "WITH", "SHOW", "DESCRIBE", "DESC", "EXPLAIN", "EXISTS"]);

const FORBIDDEN_KEYWORDS = [
  "INSERT",
  "ALTER",
  "DROP",
  "CREATE",
  "TRUNCATE",
  "ATTACH",
  "DETACH",
  "RENAME",
  "KILL",
  "SYSTEM",
  "GRANT",
  "REVOKE",
  "OPTIMIZE",
  "EXCHANGE",
  "BACKUP",
  "RESTORE",
  "REPLACE",
  "DELETE",
  "UPDATE",
  "OUTFILE",
  "INFILE",
];

const FORBIDDEN_FUNCTIONS = [
  "url",
  "urlcluster",
  "file",
  "filecluster",
  "input",
  "dictionary",
  "meilisearch",
  "oss",
  "cosn",
  "timeseriesdata",
  "timeseriestags",
  "timeseriesmetrics",
  "timeseriesselector",
];

const FORBIDDEN_FUNCTION_FAMILIES = [
  "remote",
  "s3",
  "gcs",
  "azure",
  "hdfs",
  "hive",
  "mysql",
  "postgresql",
  "mongodb",
  "redis",
  "jdbc",
  "odbc",
  "sqlite",
  "executable",
  "cluster",
  "iceberg",
  "deltalake",
  "hudi",
  "paimon",
  "ytsaurus",
  "arrowflight",
  "prometheus",
];

export type ValidatedSql =
  | { ok: true; sql: string; leadingKeyword: string; hints: string[] }
  | { ok: false; error: string };

type Stripped = { unquoted: string; bare: string; clean: string; hasSemicolonInside: boolean; error?: string };

const refused = (error: string): Stripped => ({ unquoted: "", bare: "", clean: "", hasSemicolonInside: false, error });

function stripCommentsAndStrings(input: string): Stripped {
  let clean = "";
  let unquoted = "";
  let bare = "";
  let i = 0;
  const n = input.length;
  let quote: "'" | '"' | "`" | null = null;
  const emit = (text: string) => {
    unquoted += text;
    bare += text;
  };
  const emitIdentifier = (text: string) => {
    unquoted += text;
    bare += " ".repeat(text.length);
  };

  while (i < n) {
    const ch = input[i]!;
    const next = input[i + 1];

    if (quote) {
      const identifier = quote !== "'";
      clean += ch;
      if (ch === "\\" && next !== undefined) {
        if (identifier) return refused("Backslash escapes inside quoted identifiers are not accepted");
        clean += next;
        i += 2;
        continue;
      }
      if (ch === quote) {
        if (next === quote) {
          clean += next;
          if (identifier) emitIdentifier(next);
          i += 2;
          continue;
        }
        quote = null;
        if (identifier) emit(" ");
        i++;
        continue;
      }
      if (identifier) emitIdentifier(ch);
      i++;
      continue;
    }

    if (ch === "#" || ch === "$") {
      return refused("Use -- or /* */ comments and '...' strings; # comments and $ heredocs are not accepted");
    }

    if (ch === "-" && next === "-") {
      while (i < n && input[i] !== "\n" && input[i] !== "\r") i++;
      clean += " ";
      emit(" ");
      continue;
    }

    if (ch === "/" && next === "*") {
      i += 2;
      while (i < n && !(input[i] === "*" && input[i + 1] === "/")) {
        if (input[i] === "/" && input[i + 1] === "*") return refused("Nested /* */ comments are not accepted");
        i++;
      }
      if (i >= n) return refused("Unterminated /* comment");
      i += 2;
      clean += " ";
      emit(" ");
      continue;
    }

    if (ch === "'" || ch === '"' || ch === "`") {
      quote = ch;
      clean += ch;
      emit(" ");
      i++;
      continue;
    }

    clean += ch;
    emit(ch);
    i++;
  }

  if (quote) return refused("Unterminated quoted string or identifier");
  const trimEnd = (text: string) => text.trim().replace(/;+\s*$/, "");
  const trimmedUnquoted = trimEnd(unquoted);
  const trimmedBare = trimEnd(bare);
  return { unquoted: trimmedUnquoted, bare: trimmedBare, clean: trimEnd(clean), hasSemicolonInside: trimmedBare.includes(";") };
}

const forbiddenKeyword = (kw: string) => `Forbidden SQL keyword: ${kw}. If it is a column or alias name, quote it with backticks`;

export function validateReadOnlySql(rawSql: string): ValidatedSql {
  if (typeof rawSql !== "string") return { ok: false, error: "SQL must be a string" };
  const trimmed = rawSql.trim();
  if (!trimmed) return { ok: false, error: "SQL query is empty" };
  if (trimmed.length > MAX_SQL_LENGTH) return { ok: false, error: `SQL exceeds ${MAX_SQL_LENGTH} characters` };

  const { unquoted, bare, clean, hasSemicolonInside, error } = stripCommentsAndStrings(trimmed);
  if (error) return { ok: false, error };
  if (!clean) return { ok: false, error: "SQL query is empty after stripping comments" };
  if (hasSemicolonInside) return { ok: false, error: "Multiple statements are not allowed" };

  const firstMatch = /^\s*\(?([A-Za-z]+)/.exec(unquoted);
  const leading = firstMatch?.[1]?.toUpperCase() ?? "";
  if (!ALLOWED_STARTS.has(leading)) {
    return { ok: false, error: `Only read-only queries (${[...ALLOWED_STARTS].join(", ")}) are allowed` };
  }

  if (/\bSETTINGS\s+[A-Za-z_][A-Za-z0-9_]*\s*=/i.test(unquoted)) {
    return { ok: false, error: "Inline SETTINGS overrides are not allowed; use tool parameters" };
  }
  if (/(?<!\b(?:AS|BY)\s+)(?<!,\s*)\bFORMAT(?:\s+(?!(?:ASC|DESC|NULLS)\b)[A-Za-z_][A-Za-z0-9_]*)?\s*$/i.test(bare) || /\bINTO\s+OUTFILE\b/i.test(bare)) {
    return { ok: false, error: "Omit FORMAT and INTO OUTFILE clauses; results are returned as structured JSON" };
  }
  const isShowCreate = /^\s*SHOW\s+CREATE\b/i.test(bare);
  for (const kw of FORBIDDEN_KEYWORDS) {
    if (kw === "CREATE" && isShowCreate) {
      const rest = bare.replace(/^\s*SHOW\s+CREATE\b/i, "SHOW");
      if (new RegExp(`(?<!\\.\\s*)(?<!\\bAS\\s+)\\bCREATE\\b(?!\\s*[.(])`, "i").test(rest)) {
        return { ok: false, error: forbiddenKeyword("CREATE") };
      }
      continue;
    }
    const pattern = new RegExp(`(?<!\\.\\s*)(?<!\\bAS\\s+)\\b${kw}\\b(?!\\s*[.(])`, "i");
    if (pattern.test(bare)) return { ok: false, error: forbiddenKeyword(kw) };
  }

  for (const call of unquoted.matchAll(/\b([A-Za-z_][A-Za-z0-9_]*)\s*\(/g)) {
    const fn = call[1]!.toLowerCase();
    if (FORBIDDEN_FUNCTIONS.includes(fn) || FORBIDDEN_FUNCTION_FAMILIES.some((family) => fn.startsWith(family))) {
      return { ok: false, error: `Table function ${call[1]}() is not allowed` };
    }
  }

  const hints: string[] = [];
  if (/\btelemetry\.events\b/i.test(unquoted)) {
    hints.push("Tip: querying telemetry.otel_logs directly with toDate(Timestamp) bounds avoids FINAL + map casts and is 4x–100x faster.");
  }
  if (/\btelemetry\.otel_logs\b/i.test(unquoted) && !/\btoDate\s*\(\s*Timestamp\s*\)/i.test(unquoted) && leading === "SELECT") {
    hints.push("Tip: add `toDate(Timestamp) >= today() - 7 AND toDate(Timestamp) <= today()` to enable ClickHouse partition & primary-key pruning.");
  }

  return { ok: true, sql: clean, leadingKeyword: leading, hints };
}

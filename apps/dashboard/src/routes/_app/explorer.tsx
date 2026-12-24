import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { createFileRoute } from "@tanstack/react-router";
import { Check, Copy, Download, Play } from "lucide-react";
import { useEffect, useState } from "react";
import { PageHeader, Panel } from "@/components/blocks";
import { OrchidButton, OrchidKbd, OrchidSegmentTabs, SurfaceTray } from "@/components/orchid/primitives";
import { ListSkeleton } from "@/components/section";
import { explainWorkbenchQuery, getEventSchema, getExplorerEvents, getExplorerSchema, mintAdminMcpToken, runWorkbenchQuery } from "@/lib/api";
import { formatDate, formatExact } from "@/lib/format";
import { useCopyToClipboard } from "@/lib/use-copy";
import { cn } from "@/lib/utils";

type ExplorerSearch = {
  tab?: "sql" | "mcp";
  sql?: string;
};

export const Route = createFileRoute("/_app/explorer")({
  head: () => ({ meta: [{ title: "SQL & MCP · Ardia" }] }),
  validateSearch: (search: Record<string, unknown>): ExplorerSearch => ({
    tab: search.tab === "mcp" ? "mcp" : "sql",
    sql: typeof search.sql === "string" && search.sql.trim() ? search.sql : undefined,
  }),
  component: ExplorerPage,
});

const TEMPLATES = [
  {
    label: "DAU by version",
    sql: `SELECT toString(AppVersion) AS version, count() AS pings, countIf(LogAttributes['first'] = 'true') AS new_installs\nFROM telemetry.otel_logs FINAL\nWHERE Event = 'daily_active'\n  AND ServiceName = 'ardia-app'\n  AND Lib = 'ardia-daily'\n  AND LogAttributes['$environment'] = 'production'\n  AND toDate(Timestamp) >= today() - 7 AND toDate(Timestamp) <= today()\nGROUP BY version\nORDER BY pings DESC\nLIMIT 25`,
  },
  {
    label: "Top freezes",
    sql: `SELECT LogAttributes['signature'] AS signature, uniq(DistinctId) AS users, count() AS freezes, round(sum(toUInt64OrZero(LogAttributes['freeze_ms'])) / 1000, 1) AS frozen_sec, any(LogAttributes['activity']) AS activity\nFROM telemetry.otel_logs\nWHERE Event = 'app_freeze'\n  AND ServiceName IN ('ardia-app', 'netnyahoo-app')\n  AND toDate(Timestamp) >= today() - 7 AND toDate(Timestamp) <= today()\n  AND LogAttributes['signature'] != ''\nGROUP BY signature\nORDER BY users DESC, frozen_sec DESC\nLIMIT 25`,
  },
  {
    label: "RAM & CPU by chip",
    sql: `SELECT LogAttributes['arch'] AS arch, count() AS samples, round(quantile(0.5)(toFloat64OrZero(LogAttributes['total_mb']))) AS mem_p50_mb, round(quantile(0.9)(toFloat64OrZero(LogAttributes['total_mb']))) AS mem_p90_mb, round(quantile(0.5)(toFloat64OrZero(LogAttributes['browser_cpu_pct'])), 2) AS cpu_p50_pct\nFROM telemetry.otel_logs\nWHERE Event = 'perf_memory'\n  AND ServiceName IN ('ardia-app', 'netnyahoo-app')\n  AND toDate(Timestamp) >= today() - 7 AND toDate(Timestamp) <= today()\n  AND toFloat64OrZero(LogAttributes['total_mb']) > 0\nGROUP BY arch\nORDER BY samples DESC`,
  },
  {
    label: "Referrer conv.",
    sql: `SELECT if(ref IN ('', '$direct'), 'Direct', ref) AS referrer, countIf(mac_v = 1) AS mac_visitors, countIf(mac_v = 1 AND dl = 1) AS downloads, round(100.0 * downloads / nullIf(mac_visitors, 0), 1) AS conv_pct\nFROM (\n  SELECT DistinctId, argMinIf(toString(ReferringDomain), Timestamp, Event = '$pageview') AS ref, max(Event = '$pageview' AND Os = 'Mac OS X' AND DeviceType = 'Desktop') AS mac_v, max(Event = 'download_clicked') AS dl\n  FROM telemetry.otel_logs\n  WHERE Event IN ('$pageview', 'download_clicked') AND ServiceName = 'ardia-site' AND toDate(Timestamp) >= today() - 7 AND toDate(Timestamp) <= today()\n  GROUP BY DistinctId\n)\nGROUP BY referrer\nHAVING mac_visitors >= 20\nORDER BY mac_visitors DESC\nLIMIT 20`,
  },
  {
    label: "Partitions",
    sql: `SELECT partition, count() AS parts, sum(rows) AS rows, formatReadableSize(sum(bytes_on_disk)) AS disk_size\nFROM system.parts\nWHERE database = 'telemetry' AND table = 'otel_logs' AND active\nGROUP BY partition\nORDER BY partition DESC`,
  },
] as const;

const CONNECTION_LABELS: Record<"internal" | "url" | "unconfigured", string> = {
  internal: "internal network",
  url: "direct URL",
  unconfigured: "an unconfigured connection",
};

const quoteIdentifier = (name: string) => `\`${name.replaceAll("`", "``")}\``;

function CopyButton({ text, label = "Copy" }: { text: string; label?: string }) {
  const { copied, copy } = useCopyToClipboard();
  return (
    <OrchidButton
      tone="ghost"
      size="xs"
      onClick={() => {
        copy(text);
      }}
    >
      {copied ? <Check className="size-3 text-[var(--orchid-success)]" /> : <Copy className="size-3" />}
      {copied ? "Copied" : label}
    </OrchidButton>
  );
}

function ExplorerPage() {
  const search = Route.useSearch();
  const navigate = Route.useNavigate();
  const tab = search.tab ?? "sql";
  const setTab = (next: "sql" | "mcp") => {
    void navigate({ search: (prev) => ({ ...prev, tab: next === "sql" ? undefined : next }) });
  };
  const [sql, setSql] = useState(search.sql ?? TEMPLATES[0].sql);
  const [selectedEvent, setSelectedEvent] = useState<string | null>(null);
  const [ttlDays, setTtlDays] = useState(30);
  const [minted, setMinted] = useState<{ token: string; expiresAt: number } | null>(null);

  useEffect(() => {
    if (search.sql) setSql(search.sql);
  }, [search.sql]);

  const schemaQuery = useQuery({
    queryKey: ["explorer-schema"],
    queryFn: () => getExplorerSchema(),
    staleTime: 60_000,
  });

  const eventsQuery = useQuery({
    queryKey: ["explorer-events"],
    queryFn: () => getExplorerEvents(),
    staleTime: 60_000,
  });

  const eventInspect = useQuery({
    queryKey: ["explorer-event", selectedEvent],
    queryFn: () => getEventSchema({ data: { event: selectedEvent! } }),
    enabled: Boolean(selectedEvent),
  });

  const queryClient = useQueryClient();
  const runMutation = useMutation({
    mutationFn: (querySql: string) => runWorkbenchQuery({ data: { sql: querySql, maxRows: 500 } }),
    onSettled: () => queryClient.invalidateQueries({ queryKey: ["explorer-schema"], refetchType: "none" }),
  });

  const explainMutation = useMutation({
    mutationFn: (querySql: string) => explainWorkbenchQuery({ data: { sql: querySql } }),
  });

  const tokenMutation = useMutation({
    mutationFn: (days: number) => mintAdminMcpToken({ data: { ttlDays: days } }),
    onSuccess: (res) => setMinted(res),
  });

  const submitQuery = () => {
    if (runMutation.isPending || !sql.trim()) return;
    runMutation.mutate(sql);
  };

  const submitExplain = () => {
    if (explainMutation.isPending || !sql.trim()) return;
    explainMutation.mutate(sql);
  };
  const explainIsCurrent = explainMutation.variables === sql;

  const origin = typeof window !== "undefined" ? window.location.origin : "https://dash.ardia.dev";
  const mcpUrl = `${origin}/mcp`;
  const displayToken = minted?.token ?? "<MINT_ADMIN_TOKEN_ABOVE>";

  const claudeCmd = `claude mcp add --transport http ardia-clickhouse "${mcpUrl}" --header "Authorization: Bearer ${displayToken}"`;
  const cursorJson = JSON.stringify(
    {
      mcpServers: {
        "ardia-clickhouse": {
          url: mcpUrl,
          headers: { Authorization: `Bearer ${displayToken}` },
        },
      },
    },
    null,
    2,
  );

  const exportCsv = () => {
    const res = runMutation.data;
    if (!res) return;
    const escape = (v: unknown) => {
      const raw = v == null ? "" : typeof v === "object" ? JSON.stringify(v) : String(v);
      const s = typeof v === "string" && /^[=+\-@\t\r]/.test(raw) ? `'${raw}` : raw;
      return /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
    };
    const header = res.columns.map((c) => escape(c.name)).join(",");
    const body = res.rows.map((r) => r.map(escape).join(",")).join("\n");
    const blob = new Blob([`${header}\n${body}`], { type: "text/csv;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `ardia-query-${Date.now()}.csv`;
    a.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  };

  return (
    <>
      <PageHeader
        title="SQL & MCP"
        description={
          schemaQuery.data?.schema.connection
            ? `Read-only ClickHouse via ${CONNECTION_LABELS[schemaQuery.data.schema.connection.mode]} (${schemaQuery.data.schema.connection.target ?? "no target"}) and admin Streamable HTTP MCP.`
            : "Read-only ClickHouse workbench and admin Streamable HTTP MCP server."
        }
      >
        <OrchidSegmentTabs
          idPrefix="explorer"
          ariaLabel="Explorer mode"
          value={tab}
          onChange={setTab}
          items={[
            { id: "sql", label: "SQL Workbench" },
            { id: "mcp", label: "Admin MCP", badge: schemaQuery.data?.tools.length },
          ]}
        />
      </PageHeader>

      {tab === "mcp" ? (
        <div role="tabpanel" id="explorer-panel-mcp" aria-labelledby="explorer-tab-mcp" className="grid gap-5 xl:grid-cols-12">
          <div className="grid min-w-0 content-start gap-5 xl:col-span-7">
            <Panel
              title="Admin MCP connection"
              description="Signed HMAC-SHA256 Bearer tokens tied to your admin account. A token works until it expires or your admin access is removed; minting another does not revoke earlier ones. Read-only ClickHouse guardrails and readonly=2 are enforced on every request."
            >
              <div className="grid gap-4">
                <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border pb-3">
                  <div className="grid gap-0.5">
                    <span className="text-[11px] text-muted-foreground">Endpoint</span>
                    <code className="font-mono text-xs text-foreground">{mcpUrl}</code>
                  </div>
                  <CopyButton text={mcpUrl} label="Copy URL" />
                </div>

                <div className="flex flex-wrap items-center gap-2">
                  <select
                    aria-label="Token lifetime"
                    value={ttlDays}
                    onChange={(e) => setTtlDays(Number(e.target.value))}
                    className="h-8 rounded-lg border border-border bg-surface px-2.5 text-xs font-medium text-foreground"
                  >
                    <option value={1}>24 hours</option>
                    <option value={7}>7 days</option>
                    <option value={30}>30 days</option>
                    <option value={90}>90 days</option>
                  </select>
                  <OrchidButton tone="solid" size="md" disabled={tokenMutation.isPending} onClick={() => tokenMutation.mutate(ttlDays)}>
                    {tokenMutation.isPending ? "Minting…" : minted ? "Mint another token" : "Mint admin token"}
                  </OrchidButton>
                  {minted ? <span className="text-xs text-muted-foreground">Expires {formatDate(minted.expiresAt)}</span> : null}
                </div>

                {tokenMutation.isError ? (
                  <p role="alert" className="text-xs text-[var(--orchid-danger)]">
                    {tokenMutation.error instanceof Error ? tokenMutation.error.message : "Failed to mint token"}
                  </p>
                ) : null}

                {minted ? (
                  <div className="grid gap-1.5 rounded-lg border border-border bg-surface-weak p-3">
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-[11px] font-medium text-foreground">Bearer token (shown once)</span>
                      <CopyButton text={minted.token} label="Copy token" />
                    </div>
                    <code className="break-all font-mono text-[11px] text-muted-foreground">{minted.token}</code>
                  </div>
                ) : null}

                <div className="grid min-w-0 gap-3 pt-1">
                  <div className="grid min-w-0 gap-1.5">
                    <div className="flex items-center justify-between">
                      <span className="text-xs font-medium text-foreground">Claude Code</span>
                      <CopyButton text={claudeCmd} />
                    </div>
                    <pre className="max-w-full overflow-x-auto rounded-lg border border-border bg-surface-weak p-3 font-mono text-[11px] text-foreground">{claudeCmd}</pre>
                  </div>
                  <div className="grid min-w-0 gap-1.5">
                    <div className="flex items-center justify-between">
                      <span className="text-xs font-medium text-foreground">Cursor / MCP JSON</span>
                      <CopyButton text={cursorJson} />
                    </div>
                    <pre className="max-w-full overflow-x-auto rounded-lg border border-border bg-surface-weak p-3 font-mono text-[11px] text-foreground">{cursorJson}</pre>
                  </div>
                </div>
              </div>
            </Panel>
          </div>

          <div className="grid min-w-0 content-start gap-5 xl:col-span-5">
            <Panel title="MCP tools" description="Streamable HTTP JSON-RPC 2.0 tools on /mcp.">
              {schemaQuery.isError ? (
                <div role="alert" className="flex items-center justify-between gap-3 text-xs text-[var(--orchid-danger)]">
                  <span>{schemaQuery.error instanceof Error ? schemaQuery.error.message : "Failed to load MCP tools"}</span>
                  <OrchidButton tone="ghost" size="xs" onClick={() => void schemaQuery.refetch()}>
                    Retry
                  </OrchidButton>
                </div>
              ) : (
                <div className="divide-y divide-border/70">
                  {(schemaQuery.data?.tools ?? []).map((t) => (
                    <div key={t.name} className="py-2.5 first:pt-0 last:pb-0">
                      <code className="font-mono text-xs font-medium text-foreground">{t.name}</code>
                      <p className="mt-0.5 text-xs text-pretty text-muted-foreground">{t.description}</p>
                    </div>
                  ))}
                </div>
              )}
            </Panel>

            <Panel title="Recent queries" description="Live server timings and bytes read across dashboard and MCP.">
              {schemaQuery.isError ? (
                <div role="alert" className="flex items-center justify-between gap-3 text-xs text-[var(--orchid-danger)]">
                  <span>{schemaQuery.error instanceof Error ? schemaQuery.error.message : "Failed to load query stats"}</span>
                  <OrchidButton tone="ghost" size="xs" onClick={() => void schemaQuery.refetch()}>
                    Retry
                  </OrchidButton>
                </div>
              ) : schemaQuery.data?.schema.queryStats?.recent.length ? (
                <div className="max-h-72 divide-y divide-border/60 overflow-y-auto">
                  {schemaQuery.data.schema.queryStats.recent.slice(0, 15).map((r, idx) => (
                    <div key={`${r.at}-${idx}`} className="flex items-center justify-between gap-3 py-2 text-[11px] tnum">
                      <span className="truncate font-mono text-muted-foreground" title={r.label}>
                        {r.label}
                      </span>
                      <span className="shrink-0 font-mono text-foreground">
                        {r.serverMs}ms · {(r.bytesRead / 1_048_576).toFixed(1)}MB
                      </span>
                    </div>
                  ))}
                </div>
              ) : (
                <p className="py-4 text-center text-xs text-muted-foreground">No queries recorded yet.</p>
              )}
            </Panel>
          </div>
        </div>
      ) : (
        <div role="tabpanel" id="explorer-panel-sql" aria-labelledby="explorer-tab-sql" className="grid gap-5 xl:grid-cols-12">
          <div className="grid min-w-0 content-start gap-5 xl:col-span-8">
            <SurfaceTray
              innerClassName="overflow-hidden"
              footer={
                <>
                  <div className="flex flex-wrap items-center gap-1">
                    {TEMPLATES.map((tpl) => (
                      <button
                        key={tpl.label}
                        type="button"
                        onClick={() => setSql(tpl.sql)}
                        className="cursor-pointer rounded-md px-2 py-1 text-[11px] text-muted-foreground transition-colors duration-150 hover:bg-surface hover:text-foreground"
                      >
                        {tpl.label}
                      </button>
                    ))}
                  </div>
                  <div className="flex items-center gap-1.5">
                    <OrchidButton tone="ghost" size="sm" disabled={explainMutation.isPending || !sql.trim()} onClick={submitExplain}>
                      EXPLAIN
                    </OrchidButton>
                    <OrchidButton tone="solid" size="sm" disabled={runMutation.isPending} onClick={submitQuery}>
                      <Play className="size-3" />
                      {runMutation.isPending ? "Running…" : "Run"}
                      <OrchidKbd className="ml-0.5 border-background/20 bg-transparent text-background/80">⌘↵</OrchidKbd>
                    </OrchidButton>
                  </div>
                </>
              }
            >
              <textarea
                aria-label="ClickHouse SQL query"
                value={sql}
                onChange={(e) => setSql(e.target.value)}
                onKeyDown={(e) => {
                  if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                    e.preventDefault();
                    submitQuery();
                  }
                }}
                spellCheck={false}
                rows={9}
                className="w-full resize-y bg-transparent p-3.5 font-mono text-[12px] leading-relaxed text-foreground focus:outline-none"
                placeholder="SELECT ... FROM telemetry.otel_logs WHERE Event = '...' AND toDate(Timestamp) >= today() - 7"
              />
            </SurfaceTray>

            {runMutation.isError ? (
              <p role="alert" className="rounded-xl border border-[var(--orchid-danger-border)] bg-[var(--orchid-danger-subtle)] px-4 py-3 text-xs text-[var(--orchid-danger)]">
                {runMutation.error instanceof Error ? runMutation.error.message : String(runMutation.error)}
              </p>
            ) : null}

            {explainMutation.isError && explainIsCurrent ? (
              <p role="alert" className="rounded-xl border border-[var(--orchid-danger-border)] bg-[var(--orchid-danger-subtle)] px-4 py-3 text-xs text-[var(--orchid-danger)]">
                EXPLAIN failed: {explainMutation.error instanceof Error ? explainMutation.error.message : String(explainMutation.error)}
              </p>
            ) : null}

            {explainMutation.data && explainIsCurrent ? (
              <Panel
                title="EXPLAIN indexes = 1"
                description={`Completed in ${explainMutation.data.serverMs} ms.`}
                action={
                  <OrchidButton tone="ghost" size="xs" onClick={() => explainMutation.reset()}>
                    Clear
                  </OrchidButton>
                }
              >
                <pre className="max-h-72 overflow-auto rounded-lg border border-border bg-surface-weak p-3 font-mono text-[11px] leading-relaxed text-foreground">
                  {explainMutation.data.plan}
                </pre>
              </Panel>
            ) : null}

            {runMutation.data ? (
              <Panel
                title="Results"
                description={
                  <span className="font-mono text-[11px] tnum">
                    {formatExact(runMutation.data.rowCount)} rows · {runMutation.data.serverMs} ms server · {formatExact(runMutation.data.rowsRead)} read ·{" "}
                    {(runMutation.data.bytesRead / 1_048_576).toFixed(2)} MB
                    {runMutation.data.truncated ? " · capped at 500" : ""}
                  </span>
                }
                action={
                  <OrchidButton tone="ghost" size="xs" onClick={exportCsv}>
                    <Download className="size-3" />
                    CSV
                  </OrchidButton>
                }
              >
                {runMutation.data.hints.length > 0 ? (
                  <div className="mb-3 rounded-lg bg-[var(--orchid-warn-subtle)] px-3 py-2 text-xs text-[var(--orchid-warn)]">
                    {runMutation.data.hints.map((h) => (
                      <div key={h}>{h}</div>
                    ))}
                  </div>
                ) : null}
                <div className="max-h-[460px] overflow-auto">
                  <table className="w-full text-left font-mono text-[11.5px] tnum">
                    <thead className="sticky top-0 bg-card">
                      <tr className="border-b border-border">
                        {runMutation.data.columns.map((c, columnIndex) => (
                          <th key={columnIndex} className="whitespace-nowrap px-2.5 py-2 font-medium text-foreground first:pl-0 last:pr-0">
                            <div>{c.name}</div>
                            <div className="text-[9.5px] font-normal text-muted-foreground">{c.type}</div>
                          </th>
                        ))}
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-border/60">
                      {runMutation.data.rows.map((row, rIdx) => (
                        <tr key={rIdx}>
                          {row.map((cell, cIdx) => (
                            <td key={cIdx} className="max-w-[340px] truncate whitespace-nowrap px-2.5 py-1.5 text-foreground first:pl-0 last:pr-0" title={cell == null ? "" : String(cell)}>
                              {cell == null ? <span className="text-muted-foreground">null</span> : typeof cell === "object" ? JSON.stringify(cell) : String(cell)}
                            </td>
                          ))}
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </Panel>
            ) : null}
          </div>

          <div className="grid min-w-0 content-start gap-5 xl:col-span-4">
            <Panel title="Tables & views" description="Click to load a preview query.">
              {schemaQuery.isLoading ? (
                <ListSkeleton rows={5} />
              ) : schemaQuery.isError ? (
                <div role="alert" className="flex items-center justify-between gap-3 text-xs text-[var(--orchid-danger)]">
                  <span>{schemaQuery.error instanceof Error ? schemaQuery.error.message : "Failed to load tables"}</span>
                  <OrchidButton tone="ghost" size="xs" onClick={() => void schemaQuery.refetch()}>
                    Retry
                  </OrchidButton>
                </div>
              ) : (
                <div className="divide-y divide-border/60">
                  {(schemaQuery.data?.schema.tables ?? []).map((t) => (
                    <button
                      key={`${t.database}.${t.name}`}
                      type="button"
                      onClick={() =>
                        setSql(
                          t.name === "otel_logs"
                            ? `SELECT Timestamp, ServiceName, Event, DistinctId, AppVersion\nFROM telemetry.otel_logs\nWHERE Event != '' AND toDate(Timestamp) = today()\nORDER BY Timestamp DESC\nLIMIT 50`
                            : `SELECT * FROM ${quoteIdentifier(t.database)}.${quoteIdentifier(t.name)} LIMIT 50`,
                        )
                      }
                      className="flex w-full cursor-pointer items-center justify-between gap-2 py-2 text-left text-xs transition-colors duration-100 hover:text-foreground"
                    >
                      <span className="min-w-0">
                        <span className="block truncate font-mono font-medium text-foreground">
                          {t.database}.{t.name}
                        </span>
                        <span className="text-[11px] text-muted-foreground">{t.engine}</span>
                      </span>
                      <span className="shrink-0 font-mono text-[11px] text-muted-foreground tnum">
                        {t.rows !== null ? `${formatExact(t.rows)}${t.size ? ` · ${t.size}` : ""}` : "view"}
                      </span>
                    </button>
                  ))}
                </div>
              )}
            </Panel>

            <Panel title="Top events (7d)" description="Click to inspect LogAttributes keys.">
              {eventsQuery.isLoading ? (
                <ListSkeleton rows={8} />
              ) : eventsQuery.isError ? (
                <div role="alert" className="flex items-center justify-between gap-3 text-xs text-[var(--orchid-danger)]">
                  <span>{eventsQuery.error instanceof Error ? eventsQuery.error.message : "Failed to load events"}</span>
                  <OrchidButton tone="ghost" size="xs" onClick={() => void eventsQuery.refetch()}>
                    Retry
                  </OrchidButton>
                </div>
              ) : (
                <div className="max-h-72 divide-y divide-border/50 overflow-y-auto">
                  {(eventsQuery.data?.events ?? []).map((ev) => (
                    <button
                      key={ev.event}
                      type="button"
                      onClick={() => setSelectedEvent(ev.event)}
                      className={cn(
                        "flex w-full cursor-pointer items-center justify-between gap-2 py-1.5 text-left text-xs transition-colors duration-100",
                        selectedEvent === ev.event ? "font-medium text-foreground" : "text-muted-foreground hover:text-foreground",
                      )}
                    >
                      <span className="truncate font-mono">{ev.event}</span>
                      <span className="shrink-0 font-mono text-[11px] tnum">{formatExact(ev.count)}</span>
                    </button>
                  ))}
                </div>
              )}
              {selectedEvent ? (
                <div className="mt-3 grid gap-2 border-t border-border pt-3">
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-mono text-xs font-medium text-foreground">{selectedEvent}</span>
                    <OrchidButton
                      tone="ghost"
                      size="xs"
                      onClick={() =>
                        setSql(
                          `SELECT Timestamp, ServiceName, AppVersion, DistinctId, LogAttributes\nFROM telemetry.otel_logs\nWHERE Event = '${selectedEvent.replace(/\\/g, "\\\\").replace(/'/g, "''")}' AND toDate(Timestamp) >= today() - 7 AND toDate(Timestamp) <= today()\nORDER BY Timestamp DESC\nLIMIT 50`,
                        )
                      }
                    >
                      Insert SQL
                    </OrchidButton>
                  </div>
                  {eventInspect.isLoading ? (
                    <ListSkeleton rows={4} />
                  ) : eventInspect.isError ? (
                    <div role="alert" className="flex items-center justify-between gap-3 text-xs text-[var(--orchid-danger)]">
                      <span>{eventInspect.error instanceof Error ? eventInspect.error.message : "Failed to inspect event"}</span>
                      <OrchidButton tone="ghost" size="xs" onClick={() => void eventInspect.refetch()}>
                        Retry
                      </OrchidButton>
                    </div>
                  ) : eventInspect.data && "attributes" in eventInspect.data && eventInspect.data.attributes ? (
                    <div className="max-h-56 divide-y divide-border/50 overflow-y-auto">
                      {eventInspect.data.attributes.map((attr) => (
                        <div key={attr.key} className="flex items-center justify-between gap-2 py-1 font-mono text-[10.5px]">
                          <span className="truncate text-foreground">{attr.key}</span>
                          <span className="max-w-[140px] truncate text-muted-foreground" title={attr.sampleValue}>
                            {attr.sampleValue || "''"}
                          </span>
                        </div>
                      ))}
                    </div>
                  ) : null}
                </div>
              ) : null}
            </Panel>
          </div>
        </div>
      )}
    </>
  );
}

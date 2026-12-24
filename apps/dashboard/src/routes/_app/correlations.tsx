import { useQuery } from "@tanstack/react-query";
import { Link, createFileRoute, useNavigate } from "@tanstack/react-router";
import { ArrowLeftRight, Check, Code2, Copy } from "lucide-react";
import { useMemo, useState } from "react";
import {
  Area,
  CartesianGrid,
  ComposedChart,
  Line,
  ResponsiveContainer,
  Scatter,
  ScatterChart,
  Tooltip,
  XAxis,
  YAxis,
  ZAxis,
} from "recharts";
import { PageHeader, Panel } from "@/components/blocks";
import { SERIES_COLORS } from "@/components/charts";
import { DataTable } from "@/components/data-table";
import { OrchidButton, OrchidSegmentTabs } from "@/components/orchid/primitives";
import { ChartSkeleton, TableSkeleton, useRange } from "@/components/section";
import { getCorrelationCohorts, getCorrelationMetrics, getCorrelationTimeSeries } from "@/lib/api";
import { rangeSentence } from "@/lib/compare";
import { useCopyToClipboard } from "@/lib/use-copy";
import {
  COHORT_OUTCOMES,
  CORRELATION_METRICS,
  CORRELATION_PRESETS,
  CORRELATION_SEGMENTS,
  TIMESERIES_METRICS,
  formatMetricValue,
  formatSlope,
  type CohortOutcomeId,
  type CorrelationMetricId,
  type CorrelationPreset,
  type SegmentId,
  type TimeSeriesMetricId,
} from "@/lib/correlations";
import { formatBucket, formatExact, formatPercent, formatTick } from "@/lib/format";
import { cn } from "@/lib/utils";

type Mode = "scatter" | "cohorts" | "timeseries";

type CorrelationSearch = {
  mode?: Mode;
  x?: CorrelationMetricId;
  y?: CorrelationMetricId;
  segment?: SegmentId;
  outcome?: CohortOutcomeId;
  left?: TimeSeriesMetricId;
  right?: TimeSeriesMetricId;
};

export const Route = createFileRoute("/_app/correlations")({
  head: () => ({ meta: [{ title: "Correlations · Ardia" }] }),
  validateSearch: (search: Record<string, unknown>): CorrelationSearch => ({
    mode: search.mode === "cohorts" || search.mode === "timeseries" ? search.mode : "scatter",
    x: CORRELATION_METRICS.some((m) => m.id === search.x) ? (search.x as CorrelationMetricId) : undefined,
    y: CORRELATION_METRICS.some((m) => m.id === search.y) ? (search.y as CorrelationMetricId) : undefined,
    segment: CORRELATION_SEGMENTS.some((s) => s.id === search.segment) ? (search.segment as SegmentId) : undefined,
    outcome: COHORT_OUTCOMES.some((o) => o.id === search.outcome) ? (search.outcome as CohortOutcomeId) : undefined,
    left: TIMESERIES_METRICS.some((m) => m.id === search.left) ? (search.left as TimeSeriesMetricId) : undefined,
    right: TIMESERIES_METRICS.some((m) => m.id === search.right) ? (search.right as TimeSeriesMetricId) : undefined,
  }),
  component: CorrelationsPage,
});

const SELECT_CLS =
  "h-8 rounded-lg border border-border bg-surface px-2.5 text-xs font-medium text-foreground focus:outline-none focus:ring-2 focus:ring-ring/40";

function tooltipNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function QueryError({ what, error, onRetry }: { what: string; error: unknown; onRetry: () => void }) {
  return (
    <div role="alert" className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-[var(--orchid-danger-border)] bg-[var(--orchid-danger-subtle)] px-4 py-3 text-xs text-[var(--orchid-danger)]">
      <span>
        Failed to compute {what}: {error instanceof Error ? error.message : String(error)}
      </span>
      <OrchidButton tone="ghost" size="xs" onClick={onRetry}>
        Retry
      </OrchidButton>
    </div>
  );
}

function strengthColor(r: number | null): string {
  if (r === null) return "text-muted-foreground";
  const a = Math.abs(r);
  if (a >= 0.5) return r > 0 ? "text-[var(--orchid-success)]" : "text-[var(--orchid-warn)]";
  if (a >= 0.25) return "text-[var(--orchid-accent)]";
  return "text-muted-foreground";
}

function SqlPreview({ sql }: { sql: string }) {
  const [open, setOpen] = useState(false);
  const { copied, copy } = useCopyToClipboard();
  const range = useRange();
  return (
    <div className="grid gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <OrchidButton tone="ghost" size="xs" onClick={() => setOpen((v) => !v)}>
          <Code2 className="size-3" />
          {open ? "Hide SQL" : "View SQL"}
        </OrchidButton>
        <OrchidButton
          tone="ghost"
          size="xs"
          onClick={() => {
            copy(sql);
          }}
        >
          {copied ? <Check className="size-3 text-[var(--orchid-success)]" /> : <Copy className="size-3" />}
          {copied ? "Copied" : "Copy"}
        </OrchidButton>
        <Link to="/explorer" search={{ ...(range === "7d" ? {} : { range }), sql }} className="text-xs text-muted-foreground hover:text-foreground">
          Open in SQL workbench
        </Link>
      </div>
      {open ? (
        <pre className="max-h-60 overflow-auto rounded-lg border border-border bg-surface-weak p-3 font-mono text-[11px] leading-relaxed text-foreground">
          {sql}
        </pre>
      ) : null}
    </div>
  );
}

function CorrelationsPage() {
  const range = useRange();
  const search = Route.useSearch();
  const navigate = useNavigate({ from: Route.fullPath });

  const mode: Mode = search.mode ?? "scatter";
  const x: CorrelationMetricId = search.x ?? "tabs";
  const y: CorrelationMetricId = search.y ?? "total_mb";
  const segment: SegmentId = search.segment ?? "channel";
  const outcome: CohortOutcomeId = search.outcome ?? "retained_2d";
  const left: TimeSeriesMetricId = search.left ?? "site_mac_visitors";
  const right: TimeSeriesMetricId = search.right ?? "new_installs";

  const update = (patch: Partial<CorrelationSearch>) => {
    void navigate({ search: (prev) => ({ ...prev, ...patch }) });
  };

  const applyPreset = (p: CorrelationPreset) => {
    void navigate({
      search: (prev) => ({
        range: prev.range,
        mode: p.mode,
        x: p.x,
        y: p.y,
        segment: p.segment,
        outcome: p.outcome,
        left: p.left,
        right: p.right,
      }),
    });
  };

  return (
    <>
      <PageHeader
        title="Correlations"
        description={`${rangeSentence(range)}. Test relationships across telemetry metrics, behavioral cohorts, and lagged time series.`}
      >
        <OrchidSegmentTabs
          idPrefix="correlations-mode"
          ariaLabel="Correlation analysis mode"
          value={mode}
          onChange={(next) => update({ mode: next })}
          items={[
            { id: "scatter", label: "Metric × Metric" },
            { id: "cohorts", label: "Cohort Lift" },
            { id: "timeseries", label: "Time-Series" },
          ]}
        />
      </PageHeader>

      <div className="flex flex-wrap items-center gap-1.5">
        {CORRELATION_PRESETS.map((p) => {
          const active =
            p.mode === mode &&
            (p.mode === "scatter"
              ? p.x === x && p.y === y && (p.segment ?? "none") === segment
              : p.mode === "cohorts"
                ? p.outcome === outcome
                : p.left === left && p.right === right);
          return (
            <button
              key={p.id}
              type="button"
              onClick={() => applyPreset(p)}
              aria-pressed={active}
              className={cn(
                "cursor-pointer rounded-md px-2.5 py-1 text-xs transition-colors duration-150",
                active ? "bg-foreground font-medium text-background" : "bg-surface-subtle text-muted-foreground hover:text-foreground",
              )}
              title={p.subtitle}
            >
              {p.title}
            </button>
          );
        })}
      </div>

      <div role="tabpanel" id={`correlations-mode-panel-${mode}`} aria-labelledby={`correlations-mode-tab-${mode}`}>
        {mode === "scatter" ? <ScatterLab range={range} x={x} y={y} segment={segment} onChange={update} /> : null}
        {mode === "cohorts" ? <CohortsLab range={range} outcome={outcome} onChange={update} /> : null}
        {mode === "timeseries" ? <TimeSeriesLab range={range} left={left} right={right} onChange={update} /> : null}
      </div>
    </>
  );
}

function ScatterLab({
  range,
  x,
  y,
  segment,
  onChange,
}: {
  range: ReturnType<typeof useRange>;
  x: CorrelationMetricId;
  y: CorrelationMetricId;
  segment: SegmentId;
  onChange: (patch: Partial<CorrelationSearch>) => void;
}) {
  const [chartView, setChartView] = useState<"trend" | "scatter">("trend");
  const q = useQuery({
    queryKey: ["correlate", "scatter", range, x, y, segment],
    queryFn: ({ signal }) => getCorrelationMetrics({ data: { range, x, y, segment }, signal }),
  });

  const groupedMetrics = useMemo(() => {
    const map = new Map<string, (typeof CORRELATION_METRICS)[number][]>();
    for (const m of CORRELATION_METRICS) map.set(m.group, [...(map.get(m.group) ?? []), m]);
    return [...map.entries()];
  }, []);

  const data = q.data;
  const binRows = useMemo(
    () =>
      (data?.bins ?? []).map((b) => ({
        xMid: b.xMid,
        band: [b.p25, b.p90] as [number, number],
        p25: b.p25,
        p50: b.p50,
        p90: b.p90,
        count: b.count,
      })),
    [data?.bins],
  );

  const segmentSeries = useMemo(() => {
    if (!data) return [];
    const bySeg = new Map<string, { x: number; y: number }[]>();
    for (const pt of data.points) {
      bySeg.set(pt.segment, [...(bySeg.get(pt.segment) ?? []), { x: pt.x, y: pt.y }]);
    }
    return [...bySeg.entries()].sort((a, b) => b[1].length - a[1].length).slice(0, 6);
  }, [data]);

  const shownPoints = useMemo(() => segmentSeries.reduce((total, [, pts]) => total + pts.length, 0), [segmentSeries]);

  return (
    <div className="grid gap-5">
      <div className="flex flex-wrap items-end gap-3 rounded-xl border border-border bg-card px-4 py-3">
        <label className="grid gap-1">
          <span className="text-[11px] text-muted-foreground">X axis</span>
          <select value={x} onChange={(e) => onChange({ x: e.target.value as CorrelationMetricId })} className={SELECT_CLS}>
            {groupedMetrics.map(([grp, list]) => (
              <optgroup key={grp} label={grp}>
                {list.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.label}
                  </option>
                ))}
              </optgroup>
            ))}
          </select>
        </label>
        <OrchidButton tone="ghost" size="sm" onClick={() => onChange({ x: y, y: x })} aria-label="Swap axes">
          <ArrowLeftRight className="size-3.5" />
        </OrchidButton>
        <label className="grid gap-1">
          <span className="text-[11px] text-muted-foreground">Y axis</span>
          <select value={y} onChange={(e) => onChange({ y: e.target.value as CorrelationMetricId })} className={SELECT_CLS}>
            {groupedMetrics.map(([grp, list]) => (
              <optgroup key={grp} label={grp}>
                {list.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.label}
                  </option>
                ))}
              </optgroup>
            ))}
          </select>
        </label>
        <label className="grid gap-1">
          <span className="text-[11px] text-muted-foreground">Segment</span>
          <select value={segment} onChange={(e) => onChange({ segment: e.target.value as SegmentId })} className={SELECT_CLS}>
            {CORRELATION_SEGMENTS.map((s) => (
              <option key={s.id} value={s.id}>
                {s.label}
              </option>
            ))}
          </select>
        </label>
        <div className="ml-auto">
          <OrchidSegmentTabs
            idPrefix={data && !q.isError ? "scatter-view" : undefined}
            ariaLabel="Chart mode"
            value={chartView}
            onChange={setChartView}
            items={[
              { id: "trend", label: "Quantiles" },
              { id: "scatter", label: "Scatter" },
            ]}
          />
        </div>
      </div>

      {q.isError ? (
        <QueryError what="correlation" error={q.error} onRetry={() => void q.refetch()} />
      ) : q.isLoading || !data ? (
        <Panel title="Computing correlation…">
          <ChartSkeleton height={320} />
        </Panel>
      ) : (
        <>
          <div className="grid grid-cols-2 divide-y divide-border rounded-xl border border-border bg-card sm:grid-cols-5 sm:divide-x sm:divide-y-0">
            <div className="grid gap-0.5 px-4 py-3">
              <span className="text-[11px] text-muted-foreground">{data.granularity === "sample" ? "Pearson r (per-user)" : "Pearson r"}</span>
              <span className="text-xl font-semibold tnum">{(data.granularity === "sample" ? data.userR : data.r) !== null ? (data.granularity === "sample" ? data.userR : data.r)!.toFixed(3) : "–"}</span>
              <span className={cn("text-[11px] font-medium", strengthColor(data.interpretation.significant ? (data.granularity === "sample" ? data.userR : data.r) : null))}>{data.interpretation.strength}</span>
            </div>
            <div className="grid gap-0.5 px-4 py-3">
              <span className="text-[11px] text-muted-foreground">R²</span>
              <span className="text-xl font-semibold tnum">
                {(() => {
                  const activeR = data.granularity === "sample" ? data.userR : data.r;
                  return activeR !== null ? `${(activeR * activeR * 100).toFixed(1)}%` : "–";
                })()}
              </span>
              <span className="text-[11px] text-muted-foreground tnum">
                {data.granularity === "sample" ? `${formatExact(data.userCount)} users · ${formatExact(data.n)} samples` : `${formatExact(data.n)} users`}
              </span>
            </div>
            <div className="grid gap-0.5 px-4 py-3">
              <span className="text-[11px] text-muted-foreground">Slope</span>
              <span className="text-xl font-semibold tnum">
                {formatSlope(data.slope, data.y.unit)}
              </span>
              <span className="text-[11px] text-muted-foreground">per +1 {data.x.shortLabel.toLowerCase()}</span>
            </div>
            <div className="grid gap-0.5 px-4 py-3">
              <span className="text-[11px] text-muted-foreground">Median {data.x.shortLabel}</span>
              <span className="text-xl font-semibold tnum">{formatMetricValue(data.medianX, data.x.unit)}</span>
              <span className="text-[11px] text-muted-foreground tnum">mean {formatMetricValue(data.meanX, data.x.unit)}</span>
            </div>
            <div className="grid gap-0.5 px-4 py-3">
              <span className="text-[11px] text-muted-foreground">Median {data.y.shortLabel}</span>
              <span className="text-xl font-semibold tnum">{formatMetricValue(data.medianY, data.y.unit)}</span>
              <span className="text-[11px] text-muted-foreground tnum">mean {formatMetricValue(data.meanY, data.y.unit)}</span>
            </div>
          </div>

          <div role="tabpanel" id={`scatter-view-panel-${chartView}`} aria-labelledby={`scatter-view-tab-${chartView}`}>
          <Panel
            title={`${data.x.label} vs ${data.y.label}`}
            description={data.interpretation.summary}
            action={<span className="text-xs text-muted-foreground">{chartView === "trend" ? "p25–p90 band · p50 curve" : `${shownPoints} sampled`}</span>}
          >
            {data.n < 3 ? (
              <p className="py-12 text-center text-xs text-muted-foreground">Not enough overlapping samples in this range for these two metrics.</p>
            ) : chartView === "trend" ? (
              <div className="h-[320px] w-full">
                <ResponsiveContainer width="100%" height="100%">
                  <ComposedChart data={binRows} margin={{ top: 12, right: 16, bottom: 12, left: 8 }}>
                    <CartesianGrid stroke="var(--grid)" vertical={false} />
                    <XAxis
                      dataKey="xMid"
                      type="number"
                      domain={["dataMin", "dataMax"]}
                      tickLine={false}
                      axisLine={false}
                      tick={{ fontSize: 11, fill: "var(--muted-foreground)" }}
                      tickFormatter={(v: number) => formatMetricValue(v, data.x.unit)}
                    />
                    <YAxis
                      tickLine={false}
                      axisLine={false}
                      width={74}
                      tick={{ fontSize: 11, fill: "var(--muted-foreground)" }}
                      tickFormatter={(v: number) => formatMetricValue(v, data.y.unit)}
                    />
                    <Tooltip
                      content={({ active, payload }) => {
                        const row = active ? (payload?.[0]?.payload as (typeof binRows)[number] | undefined) : undefined;
                        if (!row) return null;
                        return (
                          <div className="grid gap-1 rounded-lg border border-border bg-popover px-3 py-2 text-xs shadow-md tnum">
                            <div className="font-medium text-foreground">
                              {data.x.shortLabel} ≈ {formatMetricValue(row.xMid, data.x.unit)} ({formatExact(row.count)})
                            </div>
                            <div className="flex justify-between gap-4 text-muted-foreground">
                              <span>p90</span>
                              <span className="font-medium text-foreground">{formatMetricValue(row.p90, data.y.unit)}</span>
                            </div>
                            <div className="flex justify-between gap-4 text-muted-foreground">
                              <span>Median</span>
                              <span className="font-semibold text-foreground">{formatMetricValue(row.p50, data.y.unit)}</span>
                            </div>
                            <div className="flex justify-between gap-4 text-muted-foreground">
                              <span>p25</span>
                              <span className="font-medium text-foreground">{formatMetricValue(row.p25, data.y.unit)}</span>
                            </div>
                          </div>
                        );
                      }}
                    />
                    <Area dataKey="band" type="monotone" stroke="none" fill="var(--chart-1)" fillOpacity={0.14} isAnimationActive={false} />
                    <Line dataKey="p90" type="monotone" stroke="var(--muted-foreground)" strokeDasharray="4 3" strokeWidth={1.25} dot={false} isAnimationActive={false} />
                    <Line
                      dataKey="p50"
                      type="monotone"
                      stroke="var(--chart-1)"
                      strokeWidth={2}
                      dot={{ r: 3, fill: "var(--chart-1)", strokeWidth: 0 }}
                      activeDot={{ r: 4.5, stroke: "var(--card)", strokeWidth: 2 }}
                      isAnimationActive={false}
                    />
                  </ComposedChart>
                </ResponsiveContainer>
              </div>
            ) : (
              <div className="grid gap-3">
                <div className="flex flex-wrap gap-3 text-xs text-muted-foreground">
                  {segmentSeries.map(([segName, pts], i) => (
                    <span key={segName} className="inline-flex items-center gap-1.5">
                      <span className="size-2 rounded-full" style={{ backgroundColor: SERIES_COLORS[i % SERIES_COLORS.length] }} />
                      {segName} ({pts.length})
                    </span>
                  ))}
                </div>
                <div className="h-[320px] w-full">
                  <ResponsiveContainer width="100%" height="100%">
                    <ScatterChart margin={{ top: 12, right: 16, bottom: 12, left: 8 }}>
                      <CartesianGrid stroke="var(--grid)" />
                      <XAxis
                        type="number"
                        dataKey="x"
                        name={data.x.shortLabel}
                        tickLine={false}
                        axisLine={false}
                        tick={{ fontSize: 11, fill: "var(--muted-foreground)" }}
                        tickFormatter={(v: number) => formatMetricValue(v, data.x.unit)}
                      />
                      <YAxis
                        type="number"
                        dataKey="y"
                        name={data.y.shortLabel}
                        width={74}
                        tickLine={false}
                        axisLine={false}
                        tick={{ fontSize: 11, fill: "var(--muted-foreground)" }}
                        tickFormatter={(v: number) => formatMetricValue(v, data.y.unit)}
                      />
                      <ZAxis range={[24, 24]} />
                      <Tooltip
                        cursor={{ strokeDasharray: "3 3", stroke: "var(--axis)" }}
                        content={({ active, payload }) => {
                          const pt = active ? (payload?.[0]?.payload as { x: number; y: number } | undefined) : undefined;
                          if (!pt) return null;
                          return (
                            <div className="grid gap-0.5 rounded-lg border border-border bg-popover px-3 py-2 text-xs shadow-md tnum">
                              <div>
                                {data.x.shortLabel}: <span className="font-semibold">{formatMetricValue(pt.x, data.x.unit)}</span>
                              </div>
                              <div>
                                {data.y.shortLabel}: <span className="font-semibold">{formatMetricValue(pt.y, data.y.unit)}</span>
                              </div>
                            </div>
                          );
                        }}
                      />
                      {segmentSeries.map(([segName, pts], i) => (
                        <Scatter key={segName} name={segName} data={pts} fill={SERIES_COLORS[i % SERIES_COLORS.length]} fillOpacity={0.65} isAnimationActive={false} />
                      ))}
                    </ScatterChart>
                  </ResponsiveContainer>
                </div>
              </div>
            )}
            <div className="mt-4 border-t border-border/70 pt-3">
              <SqlPreview sql={data.sql} />
            </div>
          </Panel>
          </div>

          <Panel title="By segment" description={`Breakdown by ${CORRELATION_SEGMENTS.find((s) => s.id === segment)?.label.toLowerCase()}.`}>
            <DataTable
              dense
              rows={data.segments}
              rowKey={(r) => r.segment}
              initialSort={{ key: "count", desc: true }}
              columns={[
                { key: "segment", header: "Segment", sort: (r) => r.segment, cell: (r) => <span className="font-medium text-foreground">{r.segment}</span> },
                { key: "count", header: "Samples", align: "right", sort: (r) => r.count, cell: (r) => formatExact(r.count) },
                {
                  key: "r",
                  header: data.granularity === "sample" ? "Pearson r (per-user)" : "Pearson r",
                  align: "right",
                  sort: (r) => r.r ?? -2,
                  cell: (r) => <span className={cn("font-mono font-medium", strengthColor(r.significant ? r.r : null))}>{r.r !== null ? r.r.toFixed(3) : "–"}</span>,
                },
                { key: "mx", header: `Median ${data.x.shortLabel}`, align: "right", sort: (r) => r.medianX, cell: (r) => formatMetricValue(r.medianX, data.x.unit) },
                { key: "my", header: `Median ${data.y.shortLabel}`, align: "right", sort: (r) => r.medianY, cell: (r) => <span className="font-medium">{formatMetricValue(r.medianY, data.y.unit)}</span> },
                { key: "p90y", header: `p90 ${data.y.shortLabel}`, align: "right", sort: (r) => r.p90Y, cell: (r) => <span className="text-muted-foreground">{formatMetricValue(r.p90Y, data.y.unit)}</span> },
              ]}
            />
          </Panel>
        </>
      )}
    </div>
  );
}

function CohortsLab({
  range,
  outcome,
  onChange,
}: {
  range: ReturnType<typeof useRange>;
  outcome: CohortOutcomeId;
  onChange: (patch: Partial<CorrelationSearch>) => void;
}) {
  const q = useQuery({
    queryKey: ["correlate", "cohorts", range, outcome],
    queryFn: ({ signal }) => getCorrelationCohorts({ data: { range, outcome }, signal }),
  });

  const data = q.data;
  return (
    <div className="grid gap-5">
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-card px-4 py-3">
        <label className="flex items-center gap-2.5">
          <span className="text-xs text-muted-foreground">Outcome</span>
          <select value={outcome} onChange={(e) => onChange({ outcome: e.target.value as CohortOutcomeId })} className={SELECT_CLS}>
            {COHORT_OUTCOMES.map((o) => (
              <option key={o.id} value={o.id}>
                {o.label}
              </option>
            ))}
          </select>
        </label>
        {data && data.totalUsers > 0 ? (
          <span className="text-xs text-muted-foreground tnum">
            Baseline <strong className="font-medium text-foreground">{formatPercent(data.baselineRate)}</strong> ({formatExact(data.totalOutcome)} / {formatExact(data.totalUsers)} users)
          </span>
        ) : null}
      </div>

      <Panel
        title={data ? `Predictors of: ${data.outcome.label}` : "Computing cohort lift…"}
        description={data ? [data.outcome.description, data.factors.length ? data.note : null].filter(Boolean).join(". ") : "Evaluating product behaviors against the target outcome."}
      >
        {q.isError ? (
          <QueryError what="cohort lift" error={q.error} onRetry={() => void q.refetch()} />
        ) : q.isLoading || !data ? (
          <TableSkeleton rows={10} columns={6} />
        ) : data.note && !data.factors.length ? (
          <p className="text-xs text-muted-foreground">{data.note}</p>
        ) : (
          <div className="grid gap-4">
            <DataTable
              dense
              rows={data.factors}
              rowKey={(r) => r.key}
              initialSort={{ key: "z", desc: true }}
              columns={[
                {
                  key: "label",
                  header: "Behavior",
                  sort: (r) => r.label,
                  cell: (r) => (
                    <span>
                      <span className="font-medium text-foreground">{r.label}</span>
                      <span className="ml-2 text-[11px] text-muted-foreground">{r.group}</span>
                    </span>
                  ),
                },
                {
                  key: "adoption",
                  header: "Adoption",
                  align: "right",
                  sort: (r) => r.adoption,
                  cell: (r) => (
                    <span>
                      {formatPercent(r.adoption, 0)} <span className="text-muted-foreground">({formatExact(r.withCount)})</span>
                    </span>
                  ),
                },
                { key: "with", header: "With", align: "right", sort: (r) => r.withRate, cell: (r) => <span className="font-medium text-foreground">{formatPercent(r.withRate)}</span> },
                { key: "without", header: "Without", align: "right", sort: (r) => r.withoutRate, cell: (r) => <span className="text-muted-foreground">{formatPercent(r.withoutRate)}</span> },
                {
                  key: "lift",
                  header: "Lift",
                  align: "right",
                  sort: (r) => r.lift ?? 0,
                  cell: (r) => {
                    const isGood = (r.diff >= 0) === data.outcome.goodWhenHigh;
                    return (
                      <span className={cn("font-medium", !r.significant ? "text-muted-foreground" : isGood ? "text-[var(--orchid-success)]" : "text-[var(--orchid-danger)]")}>
                        {r.lift !== null ? `${r.lift.toFixed(2)}×` : "–"}
                        <span className="ml-1 text-[11px] opacity-75">
                          ({r.diff >= 0 ? "+" : ""}
                          {(r.diff * 100).toFixed(1)} pts)
                        </span>
                      </span>
                    );
                  },
                },
                {
                  key: "z",
                  header: "Adj. p",
                  align: "right",
                  sort: (r) => -r.adjustedP,
                  cell: (r) => (
                    <span className={cn("font-mono text-[11px]", r.significant ? "text-foreground" : "text-muted-foreground")}>
                      {r.test === "none" ? "–" : r.adjustedP < 0.001 ? "<0.001" : r.adjustedP.toFixed(3)}
                    </span>
                  ),
                },
              ]}
            />
            <div className="border-t border-border/70 pt-3">
              <SqlPreview sql={data.sql} />
            </div>
          </div>
        )}
      </Panel>
    </div>
  );
}

function TimeSeriesLab({
  range,
  left,
  right,
  onChange,
}: {
  range: ReturnType<typeof useRange>;
  left: TimeSeriesMetricId;
  right: TimeSeriesMetricId;
  onChange: (patch: Partial<CorrelationSearch>) => void;
}) {
  const q = useQuery({
    queryKey: ["correlate", "timeseries", range, left, right],
    queryFn: ({ signal }) => getCorrelationTimeSeries({ data: { range, left, right }, signal }),
  });

  const data = q.data;
  const rows = useMemo(
    () =>
      (data?.days ?? []).map((t, i) => ({
        t,
        left: data?.leftValues[i] ?? null,
        right: data?.rightValues[i] ?? null,
      })),
    [data],
  );

  return (
    <div className="grid gap-5">
      <div className="flex flex-wrap items-end gap-3 rounded-xl border border-border bg-card px-4 py-3">
        <label className="grid gap-1">
          <span className="text-[11px] text-muted-foreground">Left axis</span>
          <select value={left} onChange={(e) => onChange({ left: e.target.value as TimeSeriesMetricId })} className={SELECT_CLS}>
            {TIMESERIES_METRICS.map((m) => (
              <option key={m.id} value={m.id}>
                {m.group}: {m.label}
              </option>
            ))}
          </select>
        </label>
        <OrchidButton tone="ghost" size="sm" onClick={() => onChange({ left: right, right: left })} aria-label="Swap series">
          <ArrowLeftRight className="size-3.5" />
        </OrchidButton>
        <label className="grid gap-1">
          <span className="text-[11px] text-muted-foreground">Right axis</span>
          <select value={right} onChange={(e) => onChange({ right: e.target.value as TimeSeriesMetricId })} className={SELECT_CLS}>
            {TIMESERIES_METRICS.map((m) => (
              <option key={m.id} value={m.id}>
                {m.group}: {m.label}
              </option>
            ))}
          </select>
        </label>
      </div>

      {q.isError ? (
        <QueryError what="cross-correlation" error={q.error} onRetry={() => void q.refetch()} />
      ) : q.isLoading || !data ? (
        <Panel title="Computing cross-correlation…">
          <ChartSkeleton height={320} />
        </Panel>
      ) : (
        <>
          <div className="grid grid-cols-1 divide-y divide-border rounded-xl border border-border bg-card sm:grid-cols-3 sm:divide-x sm:divide-y-0">
            {data.lags.map((lag) => (
              <div key={lag.lag} className="grid gap-0.5 px-4 py-3">
                <span className="text-[11px] text-muted-foreground">{lag.label}</span>
                <span className={cn("text-xl font-semibold tnum", strengthColor(lag.significant ? lag.r : null))}>{lag.r !== null ? `r = ${lag.r.toFixed(3)}` : "–"}</span>
                <span className="text-[11px] text-muted-foreground tnum">
                  {lag.n} paired days{lag.pValue !== null ? ` · ${lag.significant ? "significant" : "not significant"}` : ""}
                </span>
              </div>
            ))}
          </div>

          <Panel
            title={`${data.left.label} vs ${data.right.label}`}
            description={data.extendedToDays ? `${data.interpretation.summary} Widened to the last ${data.extendedToDays} days so there are enough daily points.` : data.interpretation.summary}
          >
            <div className="h-[340px] w-full">
              <ResponsiveContainer width="100%" height="100%">
                <ComposedChart data={rows} margin={{ top: 12, right: 16, bottom: 8, left: 8 }}>
                  <CartesianGrid stroke="var(--grid)" vertical={false} />
                  <XAxis dataKey="t" tickLine={false} axisLine={false} minTickGap={24} tick={{ fontSize: 11, fill: "var(--muted-foreground)" }} tickFormatter={(v: number) => formatTick(v, "day")} />
                  <YAxis yAxisId="left" tickLine={false} axisLine={false} width={56} tick={{ fontSize: 11, fill: "var(--chart-1)" }} tickFormatter={(v: number) => formatMetricValue(v, data.left.unit)} />
                  <YAxis yAxisId="right" orientation="right" tickLine={false} axisLine={false} width={56} tick={{ fontSize: 11, fill: "var(--chart-2)" }} tickFormatter={(v: number) => formatMetricValue(v, data.right.unit)} />
                  <Tooltip
                    content={({ active, payload, label }) => {
                      if (!active || !payload?.length) return null;
                      return (
                        <div className="grid gap-1 rounded-lg border border-border bg-popover px-3 py-2 text-xs shadow-md tnum">
                          <div className="text-[11px] text-muted-foreground">{formatBucket(Number(label), "day")}</div>
                          <div className="flex items-center justify-between gap-4">
                            <span className="text-[var(--chart-1)]">{data.left.label}</span>
                            <span className="font-semibold text-foreground">{formatMetricValue(tooltipNumber(payload.find((p) => p.dataKey === "left")?.value), data.left.unit)}</span>
                          </div>
                          <div className="flex items-center justify-between gap-4">
                            <span className="text-[var(--chart-2)]">{data.right.label}</span>
                            <span className="font-semibold text-foreground">{formatMetricValue(tooltipNumber(payload.find((p) => p.dataKey === "right")?.value), data.right.unit)}</span>
                          </div>
                        </div>
                      );
                    }}
                  />
                  <Area yAxisId="left" dataKey="left" type="monotone" stroke="var(--chart-1)" strokeWidth={2} fill="var(--chart-1)" fillOpacity={0.1} dot={false} isAnimationActive={false} />
                  <Line yAxisId="right" dataKey="right" type="monotone" stroke="var(--chart-2)" strokeWidth={2} dot={false} isAnimationActive={false} />
                </ComposedChart>
              </ResponsiveContainer>
            </div>
          </Panel>
        </>
      )}
    </div>
  );
}

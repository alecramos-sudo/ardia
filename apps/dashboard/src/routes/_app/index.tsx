import { Link, createFileRoute } from "@tanstack/react-router";
import { ArrowRight } from "lucide-react";
import { AttentionBoard } from "@/components/attention-board";
import { Delta, PageHeader, Panel, Stat } from "@/components/blocks";
import { ListSkeleton, Loaded, StatsSkeleton, useRange, useSection } from "@/components/section";
import { Skeleton } from "@/components/ui/skeleton";
import { compareLabel, rangeSentence } from "@/lib/compare";
import { formatExact, formatMs, formatPercent } from "@/lib/format";
import { cn } from "@/lib/utils";
import type { SectionData } from "@/server/sections";
import type { InsightCardData } from "@/server/sections/insights";

export const Route = createFileRoute("/_app/")({
  head: () => ({ meta: [{ title: "Overview · Ardia" }] }),
  component: OverviewPage,
});

const TONE_DOT: Record<InsightCardData["tone"], string> = {
  positive: "bg-[var(--orchid-success)]",
  warning: "bg-[var(--orchid-warn)]",
  critical: "bg-[var(--orchid-danger)]",
  discovery: "bg-[var(--orchid-accent)]",
};

const mb = (n: number | null) => (n === null ? "–" : n >= 1024 ? `${(n / 1024).toFixed(1)} GB` : `${Math.round(n)} MB`);

function PulseCell({
  label,
  value,
  sub,
  delta,
  to,
}: {
  label: string;
  value: string;
  sub?: string;
  delta?: React.ReactNode;
  to: string;
}) {
  const range = useRange();
  return (
    <Link
      to={to}
      search={range === "7d" ? {} : { range }}
      className="group grid content-start gap-1 bg-card px-4 py-3.5 transition-colors duration-150 hover:bg-surface-weak"
    >
      <span className="text-xs text-muted-foreground group-hover:text-foreground">{label}</span>
      <span className="text-[1.4rem] leading-tight font-semibold text-foreground tnum">{value}</span>
      <span className="flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground tnum">
        {delta}
        {sub ? <span className="truncate">{sub}</span> : null}
      </span>
    </Link>
  );
}

function InsightRow({ item }: { item: InsightCardData }) {
  const pageRange = useRange();
  const range = item.correlate?.range ?? pageRange;
  const correlateSearch = item.correlate
    ? {
        ...(range === "7d" ? {} : { range }),
        mode: item.correlate.mode,
        ...(item.correlate.x ? { x: item.correlate.x } : {}),
        ...(item.correlate.y ? { y: item.correlate.y } : {}),
        ...(item.correlate.segment ? { segment: item.correlate.segment } : {}),
        ...(item.correlate.outcome ? { outcome: item.correlate.outcome } : {}),
      }
    : range === "7d"
      ? {}
      : { range };

  return (
    <Link
      to={item.correlate ? "/correlations" : item.to}
      search={correlateSearch as Record<string, string>}
      className="group flex flex-wrap items-center justify-between gap-x-6 gap-y-2 py-3.5 transition-colors duration-100 hover:bg-surface-weak/70 sm:-mx-5 sm:px-5"
    >
      <div className="flex min-w-0 flex-1 items-start gap-3">
        <span className={cn("mt-1.5 size-1.5 shrink-0 rounded-full", TONE_DOT[item.tone])} aria-hidden />
        <div className="grid min-w-0 gap-0.5">
          <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
            <span className="text-[13.5px] font-medium text-foreground">{item.headline}</span>
            <span className="text-[11px] text-muted-foreground">{item.category}</span>
          </div>
          <p className="text-xs text-pretty text-muted-foreground">{item.detail}</p>
          {item.evidence ? <p className="text-[11px] text-pretty text-muted-foreground/80">{item.evidence}</p> : null}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-3 pl-4 sm:pl-0">
        <span className="font-mono text-xs font-medium text-foreground tnum">{item.metric}</span>
        <span className="inline-flex items-center gap-1 text-xs text-muted-foreground transition-colors duration-150 group-hover:text-foreground">
          {item.correlate ? "Correlate" : "View"}
          <ArrowRight className="size-3 transition-transform duration-150 group-hover:translate-x-0.5" />
        </span>
      </div>
    </Link>
  );
}

function OverviewPage() {
  const range = useRange();
  const compare = compareLabel(range);
  const attentionQuery = useSection("attention");
  const insightsQuery = useSection("insights");

  return (
    <>
      <PageHeader title="Overview" description={`${rangeSentence(range)}. Product pulse, key correlations, and items that need attention.`} />

      <Loaded
        query={insightsQuery}
        className="grid gap-6"
        skeleton={
          <div className="grid gap-6">
            <Skeleton className="h-24 rounded-xl" />
            <Skeleton className="h-64 rounded-xl" />
          </div>
        }
      >
        {(d) => {
          const p = d.pulse;
          return (
            <>
              {d.unavailable.length ? (
                <p role="status" className="rounded-xl border border-[var(--orchid-warn-border)] bg-[var(--orchid-warn-subtle)] px-4 py-2.5 text-xs text-foreground">
                  Some figures could not load ({d.unavailable.join(", ")}) and show as “–”. They retry with the next refresh.
                </p>
              ) : null}
              <div className="grid grid-cols-2 gap-px overflow-hidden rounded-xl border border-border bg-border sm:grid-cols-3 lg:grid-cols-6">
                <PulseCell
                  label="Daily active"
                  value={p.dau !== null ? formatExact(p.dau) : "–"}
                  sub={p.estLow !== null && p.estHigh !== null ? `est ${formatExact(p.estLow)}–${formatExact(p.estHigh)}` : "yesterday"}
                  to="/users"
                />
                <PulseCell
                  label="New installs"
                  value={p.newInstallsCompleteDays !== null ? formatExact(p.newInstallsCompleteDays) : p.newInstalls !== null ? formatExact(p.newInstalls) : "–"}
                  delta={<Delta value={p.newInstallsCompleteDays} previous={p.prevNewInstallsCompleteDays} format="count" />}
                  sub={p.newInstalls !== null && p.newInstallsCompleteDays !== null ? `full days · +${formatExact(Math.max(0, p.newInstalls - p.newInstallsCompleteDays))} today` : undefined}
                  to="/users"
                />
                <PulseCell
                  label="Mac site to DL"
                  value={formatPercent(p.macConversion)}
                  delta={<Delta value={p.macConversion} previous={p.prevMacConversion} format="percent" />}
                  sub={p.macVisitors !== null ? `${formatExact(p.macDownloads)} / ${formatExact(p.macVisitors)}` : compare}
                  to="/site"
                />
                <PulseCell
                  label="Retention"
                  value={formatPercent(p.d1Retention, 0)}
                  sub={
                    p.d7Retention !== null
                      ? `${p.d1Retention !== null ? "D1 · " : "D1 pending · "}${formatPercent(p.d7Retention, 0)} D7${p.d7Historical ? " (last 14 cohorts)" : ""}`
                      : p.d1People !== null
                        ? `${formatExact(p.d1People)} people`
                        : undefined
                  }
                  to="/funnels"
                />
                <PulseCell
                  label={p.latestVersion ? `Clean sessions · ${p.latestVersion}` : "Clean sessions"}
                  value={p.cleanExitRate !== null ? `${(p.cleanExitRate * 100).toFixed(1)}%` : "–"}
                  delta={<Delta value={p.cleanExitRate} previous={p.prevCleanExitRate} format="percent" />}
                  sub={
                    p.crashesPer100Launches !== null
                      ? `${p.crashesPer100Launches.toFixed(2)} crashes/100 launches${p.prevStableVersion ? ` · vs ${p.prevStableVersion}` : ""}`
                      : undefined
                  }
                  to="/health"
                />
                <PulseCell
                  label="Warm launch"
                  value={p.warmLaunchMs !== null ? formatMs(p.warmLaunchMs) : "–"}
                  sub={`${mb(p.memoryMb)} p50 RAM`}
                  to="/performance"
                />
              </div>

              {d.insights.length > 0 ? (
                <Panel
                  title="Key findings"
                  description="Signals surfaced automatically from live ClickHouse telemetry."
                  action={
                    <Link
                      to="/correlations"
                      search={range === "7d" ? {} : { range }}
                      className="inline-flex items-center gap-1 text-xs text-muted-foreground transition-colors duration-150 hover:text-foreground"
                    >
                      Open correlations
                      <ArrowRight className="size-3" />
                    </Link>
                  }
                  bodyClassName="pb-2"
                >
                  <div className="divide-y divide-border/70">
                    {d.insights.map((item) => (
                      <InsightRow key={item.id} item={item} />
                    ))}
                  </div>
                </Panel>
              ) : null}

              <div className="grid gap-5 xl:grid-cols-2">
                <Panel
                  title="Retention drivers"
                  description="Behavior on each user's first active day vs returning within a fixed follow-up window."
                  action={
                    <Link
                      to="/correlations"
                      search={{ ...(range === "7d" ? {} : { range }), mode: "cohorts", outcome: "retained_2d" }}
                      className="inline-flex items-center gap-1 text-xs text-muted-foreground transition-colors duration-150 hover:text-foreground"
                    >
                      Full matrix
                      <ArrowRight className="size-3" />
                    </Link>
                  }
                >
                  {d.topRetentionFactors.length ? (
                    <table className="w-full text-xs tnum">
                      <thead>
                        <tr className="border-b border-border text-left text-[11px] font-medium text-muted-foreground">
                          <th className="py-2 pr-3 font-medium">Behavior</th>
                          <th className="py-2 px-2 text-right font-medium">With</th>
                          <th className="py-2 px-2 text-right font-medium">Without</th>
                          <th className="py-2 pl-2 text-right font-medium">Lift</th>
                        </tr>
                      </thead>
                      <tbody className="divide-y divide-border/60">
                        {d.topRetentionFactors.map((f) => (
                          <tr key={f.key}>
                            <td className="py-2.5 pr-3">
                              <span className="font-medium text-foreground">{f.label}</span>
                              <span className="ml-2 text-[11px] text-muted-foreground">{Math.round(f.adoption * 100)}%</span>
                            </td>
                            <td className="py-2.5 px-2 text-right font-medium text-foreground">{Math.round(f.withRate * 100)}%</td>
                            <td className="py-2.5 px-2 text-right text-muted-foreground">{Math.round(f.withoutRate * 100)}%</td>
                            <td
                              className={cn(
                                "py-2.5 pl-2 text-right font-medium",
                                f.significant ? (f.diff >= 0 ? "text-[var(--orchid-success)]" : "text-[var(--orchid-danger)]") : "text-muted-foreground",
                              )}
                            >
                              {f.lift !== null ? `${f.lift.toFixed(2)}×` : "–"}
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  ) : (
                    <p className="py-6 text-center text-xs text-muted-foreground">Not enough cohort data in this range</p>
                  )}
                </Panel>

                <Panel
                  title="Referrer conversion"
                  description="Mac visitor to download conversion by referring domain."
                  action={
                    <Link
                      to="/site"
                      search={range === "7d" ? {} : { range }}
                      className="inline-flex items-center gap-1 text-xs text-muted-foreground transition-colors duration-150 hover:text-foreground"
                    >
                      Site details
                      <ArrowRight className="size-3" />
                    </Link>
                  }
                >
                  {d.referrers.length ? (
                    <table className="w-full text-xs tnum">
                      <thead>
                        <tr className="border-b border-border text-left text-[11px] font-medium text-muted-foreground">
                          <th className="py-2 pr-3 font-medium">Source</th>
                          <th className="py-2 px-2 text-right font-medium">Mac visitors</th>
                          <th className="py-2 px-2 text-right font-medium">Downloads</th>
                          <th className="py-2 pl-2 text-right font-medium">Rate</th>
                        </tr>
                      </thead>
                      <tbody className="divide-y divide-border/60">
                        {d.referrers.map((r) => (
                          <tr key={r.referrer}>
                            <td className="py-2.5 pr-3 font-medium text-foreground">{r.referrer}</td>
                            <td className="py-2.5 px-2 text-right text-muted-foreground">{formatExact(r.macVisitors)}</td>
                            <td className="py-2.5 px-2 text-right text-muted-foreground">{formatExact(r.downloads)}</td>
                            <td className="py-2.5 pl-2 text-right">
                              <span className="font-medium text-foreground">{formatPercent(r.conversionRate)}</span>
                              <span
                                className={cn(
                                  "ml-1.5 text-[11px]",
                                  r.liftVsAverage >= 1.15 ? "text-[var(--orchid-success)]" : r.liftVsAverage <= 0.8 ? "text-[var(--orchid-warn)]" : "text-muted-foreground",
                                )}
                              >
                                {r.liftVsAverage.toFixed(1)}×
                              </span>
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  ) : (
                    <p className="py-6 text-center text-xs text-muted-foreground">No referrers with 20+ Mac visitors in this range</p>
                  )}
                </Panel>
              </div>
            </>
          );
        }}
      </Loaded>

      <Panel title="Needs attention" description="Automated triage items and pinned goals.">
        <div className="grid gap-4">
          <Loaded query={attentionQuery} skeleton={<ListSkeleton rows={4} />}>
            {(d) => <AttentionBoard items={d.items} />}
          </Loaded>
          <details className="rounded-xl border border-border bg-card px-4 py-3">
          <summary className="cursor-pointer text-sm text-muted-foreground">Key numbers</summary>
          <div className="mt-4">
            <KeyNumbers data={attentionQuery.data} loading={attentionQuery.isLoading} />
          </div>
          </details>
        </div>
      </Panel>
    </>
  );
}

function KeyNumbers({ data, loading }: { data: SectionData<"attention"> | undefined; loading: boolean }) {
  const range = useRange();
  const compare = compareLabel(range);
  const k = data?.kpis;
  return (
    <div className="grid grid-cols-2 gap-x-4 gap-y-5 sm:grid-cols-3 xl:grid-cols-6">
      {loading || !k ? (
        <StatsSkeleton count={6} />
      ) : (
        <>
          <Stat
            source="daily"
            label="Daily active, counted"
            value={k.daily ? formatExact(k.daily.dau) : "–"}
            sub={k.daily ? `yesterday · of about ${formatExact(k.daily.totalLow)}–${formatExact(k.daily.totalHigh)} running` : "no complete day yet"}
          />
          <Stat
            source="daily"
            label="Daily count covers"
            value={k.daily ? `${Math.round(k.daily.coverageLow * 100)}–${Math.round(k.daily.coverageHigh * 100)}%` : "–"}
            sub={k.dailySince ? `only ${k.dailySince}+ sends it` : undefined}
          />
          <Stat
            source={["daily", "feed"]}
            label="New installs"
            value={k.installs ? formatExact(k.installs.newInstalls.value) : "–"}
            sub={k.installs ? `${formatExact(k.installs.firstLaunches.value)} first launches (update checks)` : undefined}
          />
          <Stat
            source="site"
            label="Mac download rate"
            value={formatPercent(k.macRate?.value)}
            delta={k.macRate ? <Delta value={k.macRate.value} previous={k.macRate.previous} format="percent" /> : null}
            sub={k.macRate?.previous != null ? `vs ${formatPercent(k.macRate.previous)} ${compare}` : undefined}
          />
          <Stat
            source="app"
            label="D1 retention, opted-in"
            value={formatPercent(k.d1?.value, 0)}
            sub={k.d1 ? `${k.d1.cohorts} cohorts, ${formatExact(k.d1.people)} people` : undefined}
          />
          <Stat
            source="app"
            label={k.unclean ? `Unclean exits, ${k.unclean.version}` : "Unclean exits"}
            value={formatPercent(k.unclean?.value)}
            delta={k.unclean ? <Delta value={k.unclean.value} previous={k.unclean.previous} format="percent" goodWhenUp={false} /> : null}
            sub={k.unclean?.previousVersion ? `vs ${formatPercent(k.unclean.previous)} on ${k.unclean.previousVersion}` : undefined}
          />
        </>
      )}
    </div>
  );
}

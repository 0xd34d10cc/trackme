import { memo, useMemo } from "react";
import { KpiRow, StatTile } from "../../components/StatTile";
import { busiestPeriod, focusStats } from "../../domain/history";
import { formatDuration, formatPercent, formatPeriodLabel } from "../../lib/format";
import type { RangeModel } from "../../lib/hooks/useRangeModel";
import { DAY_MS } from "../../lib/time";

/**
 * The range's headline figures, scoped to the current focus.
 *
 * Filtering the chart to one application re-bases every tile on that
 * application — its total, the days it was actually used, the average over
 * those days, and its busiest period — so the numbers and the chart answer the
 * same question. Idle is not part of an application, so a filtered view has
 * none in play.
 *
 * The percentage each tile carries is the comparison that means something in
 * its state: unfiltered, how much of the period was spent active; filtered,
 * how much of the total this application accounts for.
 */
export const RangeSummaryTiles = memo(function RangeSummaryTiles({
  model,
  app,
  gamesOnly,
  filtered,
  appCount,
  busiest,
}: {
  model: RangeModel;
  app: string | null;
  gamesOnly: boolean;
  filtered: boolean;
  /** Distinct applications drawn as segments — excludes the "Other" roll-up. */
  appCount: number;
  busiest: ReturnType<typeof busiestPeriod>;
}) {
  const stats = useMemo(
    () => focusStats(
      app === null ? model.totals : Object.hasOwn(model.apps, app) ? model.apps[app] : undefined,
      (model.range.to - model.range.from) / DAY_MS,
    ),
    [model.totals, model.apps, model.range, app],
  );

  // The range's elapsed wall-clock time. Capped at "now" so an unfinished today
  // does not inflate the denominator — the same reason the daily view caps its
  // totals window.
  const elapsedMs = Math.max(1, Math.min(model.range.to, Date.now()) - model.range.from);
  const timeShare =
    app === null
      ? stats.activeMs / elapsedMs
      : model.totals.activeMs > 0
        ? stats.activeMs / model.totals.activeMs
        : 0;
  const dayShare = stats.dayCount > 0 ? stats.activeDays / stats.dayCount : 0;
  const timeShareLabel = app === null ? "of the range" : gamesOnly ? "of game activity"
    : filtered ? "of filtered activity" : "of visible activity";

  return (
    <KpiRow>
      <StatTile
        hero
        label="Active time"
        value={formatDuration(stats.activeMs)}
        sub={`${formatPercent(timeShare)} ${timeShareLabel}`}
        hint={
          app === null
            ? gamesOnly ? "Detected game time across the range." : "Non-idle recorded time across the range."
            : "This application's recorded time across the range."
        }
      />
      <StatTile
        label="Active days"
        value={`${stats.activeDays} / ${stats.dayCount}`}
        sub={`${formatPercent(dayShare)} of days`}
        hint="Days in the range with activity for the current selection."
      />
      <StatTile
        label="Average per day"
        value={formatDuration(stats.perActiveDayMs)}
        hint="Total time divided by the days that had activity."
      />
      <StatTile
        label={`Most active ${model.grouping}`}
        value={busiest ? formatDuration(busiest.activeMs) : "—"}
        sub={busiest ? formatPeriodLabel(busiest.period.from, busiest.period.to) : " "}
        hint={
          app === null
            ? `The ${model.grouping} with the most active time in the range.`
            : `The ${model.grouping} with the most time in this application.`
        }
      />
      {app === null && (
        <StatTile
          label="Applications"
          value={String(appCount)}
          hint="Distinct applications drawn in the chart across the range."
        />
      )}
    </KpiRow>
  );
});

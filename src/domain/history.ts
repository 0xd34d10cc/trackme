import { OTHER_LABEL } from "../lib/appIdentity";
import { DAY_MS, startOfUtcDay } from "../lib/time";
import type { ActivityTotals, HistoryAppUsage, HistoryGrouping } from "./types";

export interface HistoryPeriod {
  /** UTC bucket start, which may precede the selected range. */
  start: number;
  from: number;
  to: number;
}

export function periodStart(ms: number, grouping: HistoryGrouping): number {
  const day = startOfUtcDay(ms);
  const date = new Date(day);
  if (grouping === "week") return day - ((date.getUTCDay() + 6) % 7) * DAY_MS;
  if (grouping === "month") return date.setUTCDate(1);
  return day;
}

export function historyPeriods(from: number, to: number, grouping: HistoryGrouping): HistoryPeriod[] {
  const periods: HistoryPeriod[] = [];
  if (from >= to) return periods;
  for (let start = periodStart(from, grouping); start < to;) {
    let end = start + (grouping === "week" ? 7 : 1) * DAY_MS;
    if (grouping === "month") {
      const month = new Date(start);
      end = month.setUTCMonth(month.getUTCMonth() + 1);
    }
    periods.push({ start, from: Math.max(start, from), to: Math.min(end, to) });
    start = end;
  }
  return periods;
}

export interface PeriodStacks {
  periods: HistoryPeriod[];
  series: { app: string; values: number[] }[];
  totals: number[];
}

/** Choose each bucket's top applications from the totals already grouped in DuckDB. */
export function periodAppStacks(
  apps: Readonly<Record<string, HistoryAppUsage>>,
  periods: HistoryPeriod[],
  topN: number,
  focus: string | null,
): PeriodStacks {
  const indices = new Map(periods.map(({ start }, index) => [start, index]));
  const buckets: { app: string; durationMs: number }[][] = periods.map(() => []);
  const totals = periods.map(() => 0);

  if (focus !== null) {
    const usage = Object.hasOwn(apps, focus) ? apps[focus] : undefined;
    for (const [periodMs, durationMs] of usage?.periods ?? []) {
      const index = indices.get(periodMs);
      if (index !== undefined) totals[index] = durationMs;
    }
    return { periods, series: [{ app: focus, values: totals }], totals };
  }

  for (const [app, usage] of Object.entries(apps)) {
    for (const [periodMs, durationMs] of usage.periods) {
      const index = indices.get(periodMs);
      if (index === undefined) continue;
      buckets[index]!.push({ app, durationMs });
      totals[index]! += durationMs;
    }
  }

  const drawn = new Map<string, { app: string; values: number[]; drawnMs: number }>();
  const other = periods.map(() => 0);
  for (const [index, bucket] of buckets.entries()) {
    bucket.sort((a, b) => b.durationMs - a.durationMs || a.app.localeCompare(b.app));
    other[index] = totals[index]!;
    for (const { app, durationMs } of bucket.slice(0, topN)) {
      let entry = drawn.get(app);
      if (!entry) {
        entry = { app, values: periods.map(() => 0), drawnMs: 0 };
        drawn.set(app, entry);
      }
      entry.values[index] = durationMs;
      entry.drawnMs += durationMs;
      other[index]! -= durationMs;
    }
  }

  const series = [...drawn.values()]
    .sort((a, b) => b.drawnMs - a.drawnMs || a.app.localeCompare(b.app))
    .map(({ app, values }) => ({ app, values }));
  if (other.some((value) => value > 0)) series.push({ app: OTHER_LABEL, values: other });
  return { periods, series, totals };
}

export function busiestPeriod({ periods, totals }: PeriodStacks) {
  let bestIndex = -1;
  let activeMs = 0;
  for (const [index, value] of totals.entries()) {
    if (value > activeMs) {
      bestIndex = index;
      activeMs = value;
    }
  }
  const period = periods[bestIndex];
  return period ? { period, activeMs } : null;
}

export function focusStats(totals: ActivityTotals | undefined, dayCount: number) {
  const { activeMs, activeDays } = totals ?? { activeMs: 0, activeDays: 0 };
  return { activeMs, activeDays, dayCount, perActiveDayMs: activeDays > 0 ? activeMs / activeDays : 0 };
}

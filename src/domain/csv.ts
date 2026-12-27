import type { HistoryPeriod } from "./history";
import type { HistoryAppUsage, Interval } from "./types";

function textCell(value: string): string {
  // Quoting alone doesn't stop spreadsheets interpreting a title as a formula.
  const text = /^\s*[=+\-@]/.test(value) ? "'" + value : value;
  return '"' + text.replaceAll('"', '""') + '"';
}

function utc(ms: number): string {
  return new Date(ms).toISOString();
}

/** The timeline's clipped intervals, before the display-only "Other" roll-up. */
export function dailyCsv(intervals: readonly Interval[], showIdle: boolean): string {
  const rows = ["application,begin_utc,end_utc,duration_ms,window_title"];
  for (const interval of intervals) {
    if (interval.idle && !showIdle) continue;
    rows.push([
      textCell(interval.app), utc(interval.begin), utc(interval.end),
      interval.durationMs, textCell(interval.title),
    ].join(","));
  }
  return rows.join("\r\n") + "\r\n";
}

/** Keep History sparse and label partial weeks/months with their in-range bounds. */
export function historyCsv(
  apps: Readonly<Record<string, HistoryAppUsage>>,
  periods: readonly HistoryPeriod[],
  focus: string | null,
): string {
  const rows = ["application,period_start_utc,period_end_utc,active_ms"];
  const bounds = new Map(periods.map(({ start, from, to }) => [start, [utc(from), utc(to)]]));
  for (const app of Object.keys(apps).sort()) {
    if (focus !== null && app !== focus) continue;
    const name = textCell(app);
    for (const [start, duration] of apps[app]!.periods) {
      const period = bounds.get(start);
      if (period && duration > 0) rows.push([name, ...period, duration].join(","));
    }
  }
  return rows.join("\r\n") + "\r\n";
}

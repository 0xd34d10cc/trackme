import { describe, expect, it } from "vitest";
import { formatPeriodLabel } from "../../lib/format";
import { DAY_MS } from "../../lib/time";
import { busiestPeriod, focusStats, historyPeriods, periodAppStacks } from "../history";
import type { HistoryAppUsage } from "../types";

describe("historyPeriods", () => {
  it("starts weeks on Monday and clips both edges inside the selected range", () => {
    const from = Date.UTC(2026, 11, 31);
    const secondMonday = Date.UTC(2027, 0, 4);
    const to = Date.UTC(2027, 0, 6);
    const periods = historyPeriods(from, to, "week");

    expect(periods).toEqual([
      { start: Date.UTC(2026, 11, 28), from, to: secondMonday },
      { start: secondMonday, from: secondMonday, to },
    ]);
    expect(formatPeriodLabel(periods[0]!.from, periods[0]!.to))
      .toBe("Dec 31, 2026 – Jan 3, 2027");
  });

  it("includes leap day without extending a partial month", () => {
    const from = Date.UTC(2024, 1, 27);
    const march = Date.UTC(2024, 2, 1);
    const to = Date.UTC(2024, 2, 2);
    const periods = historyPeriods(from, to, "month");

    expect(periods).toEqual([
      { start: Date.UTC(2024, 1, 1), from, to: march },
      { start: march, from: march, to },
    ]);
    expect(formatPeriodLabel(from, march)).toBe("Feb 27 – 29, 2024");
    expect(formatPeriodLabel(march, to)).toBe("Mar 1, 2024");
  });
});

describe("periodAppStacks", () => {
  const start = Date.UTC(2026, 10, 2);
  const week = 7 * DAY_MS;
  const periods = historyPeriods(start, start + 3 * week, "week");
  const apps: Record<string, HistoryAppUsage> = {
    "alpha.exe": { activeMs: 5, activeDays: 2, periods: [[start, 1], [start + 2 * week, 4]] },
    "beta.exe": { activeMs: 8, activeDays: 2, periods: [[start, 5], [start + 2 * week, 3]] },
  };

  it("ranks applications within each period, preserves totals, and fills gaps", () => {
    const stacks = periodAppStacks(apps, periods, 1, null);
    expect(stacks.series).toEqual([
      { app: "beta.exe", values: [5, 0, 0] },
      { app: "alpha.exe", values: [0, 0, 4] },
      { app: "Other", values: [1, 0, 3] },
    ]);
    expect(stacks.totals).toEqual([6, 0, 7]);
    expect(busiestPeriod(stacks)).toEqual({ period: periods[2], activeMs: 7 });
    expect(periodAppStacks(apps, periods, 5, null).series).toHaveLength(2);
  });

  it("focuses an application across all periods and shares its totals with the tile", () => {
    const stacks = periodAppStacks(apps, periods, 1, "alpha.exe");
    expect(stacks.series).toEqual([{ app: "alpha.exe", values: [1, 0, 4] }]);
    expect(busiestPeriod(stacks)).toEqual({ period: periods[2], activeMs: 4 });
    expect(busiestPeriod(periodAppStacks(apps, periods, 1, "missing.exe"))).toBeNull();
  });

  it("breaks busiest-period ties by the earliest period", () => {
    expect(busiestPeriod({ periods, series: [], totals: [1, 1, 0] })?.period).toBe(periods[0]);
  });
});

it("computes the daily average using the active-day count even for grouped charts", () => {
  expect(focusStats({ activeMs: 120, activeDays: 3 }, 30))
    .toEqual({ activeMs: 120, activeDays: 3, dayCount: 30, perActiveDayMs: 40 });
  expect(focusStats(undefined, 30))
    .toEqual({ activeMs: 0, activeDays: 0, dayCount: 30, perActiveDayMs: 0 });
});

import { describe, expect, it } from "vitest";
import { dayWindow } from "../../lib/time";
import { dailyCsv, historyCsv } from "../csv";
import { historyPeriods } from "../history";
import { parseIntervals } from "../intervals";
import type { HistoryAppUsage } from "../types";

describe("dailyCsv", () => {
  const day = dayWindow(Date.UTC(2026, 0, 1));
  const intervals = parseIntervals([
    [day.from - 5_000, day.from + 500, 0, "idle", "afk"],
    [day.to - 250, day.to + 500, 42, "C:\\apps\\editor.exe", '文档, "draft"\r\nline 2'],
  ], day);

  it("exports each clipped interval and preserves quoted, multiline titles", () => {
    expect(dailyCsv(intervals, true)).toBe(
      "application,begin_utc,end_utc,duration_ms,window_title\r\n" +
      '"Idle",2026-01-01T00:00:00.000Z,2026-01-01T00:00:00.500Z,500,"afk"\r\n' +
      '"editor.exe",2026-01-01T23:59:59.750Z,2026-01-02T00:00:00.000Z,250,"文档, ""draft""\r\nline 2"\r\n',
    );
  });

  it("omits idle intervals when the idle lane is hidden", () => {
    const csv = dailyCsv(intervals, false);
    expect(csv).not.toContain("Idle");
    expect(csv).toContain("editor.exe");
  });

  it("keeps formula-like application names and window titles as text", () => {
    const rows = parseIntervals([[day.from, day.to, 1, "@test.exe", "  =1+2"]], day);
    const csv = dailyCsv(rows, true);
    expect(csv).toContain("\"'@test.exe\"");
    expect(csv).toContain("\"'  =1+2\"");
  });
});

describe("historyCsv", () => {
  const periods = historyPeriods(Date.UTC(2026, 11, 31), Date.UTC(2027, 0, 6), "week");
  const apps: Record<string, HistoryAppUsage> = {
    "b.exe": { activeMs: 400, activeDays: 1, periods: [[periods[1]!.start, 400]] },
    "a,c.exe": { activeMs: 900, activeDays: 1, periods: [[periods[0]!.start, 900]] },
  };
  const header = "application,period_start_utc,period_end_utc,active_ms\r\n";
  const first = '"a,c.exe",2026-12-31T00:00:00.000Z,2027-01-04T00:00:00.000Z,900\r\n';
  const second = '"b.exe",2027-01-04T00:00:00.000Z,2027-01-06T00:00:00.000Z,400\r\n';

  it("reports only recorded app periods with the clipped UTC boundaries", () => {
    expect(historyCsv(apps, periods, null)).toBe(header + first + second);
  });

  it("restricts exports to the focused application", () => {
    expect(historyCsv(apps, periods, "b.exe")).toBe(header + second);
    expect(historyCsv(apps, periods, "missing.exe")).toBe(header);
  });
});

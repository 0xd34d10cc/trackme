import type { HistoryGrouping } from "../domain/types";

/** Central query-key factory so cache entries can be found and invalidated reliably. */
export const qk = {
  /** Keyed by the day window, not the raw entries — one entry per day. */
  activities: (from: number, to: number, includeBlacklisted: boolean) => ["activities", from, to, includeBlacklisted] as const,
  historyUsage: (from: number, to: number, filter: string, includeBlacklisted: boolean, grouping: HistoryGrouping) =>
    ["historyUsage", from, to, filter, includeBlacklisted, grouping] as const,
  activeDates: () => ["activeDates"] as const,
  config: () => ["config"] as const,
};

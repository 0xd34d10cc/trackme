/** Central query-key factory so cache entries can be found and invalidated reliably. */
export const qk = {
  /** Keyed by the day window, not the raw entries — one entry per day. */
  activities: (from: number, to: number, includeBlacklisted: boolean) => ["activities", from, to, includeBlacklisted] as const,
  /** Per (day, exe) range rollup, keyed by range and active filter. */
  usageDaily: (from: number, to: number, filter: string, includeBlacklisted: boolean) =>
    ["usageDaily", from, to, filter, includeBlacklisted] as const,
  activeDates: () => ["activeDates"] as const,
  config: () => ["config"] as const,
};

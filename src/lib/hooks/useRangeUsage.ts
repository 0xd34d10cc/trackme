import { queryOptions, useQuery } from "@tanstack/react-query";
import type { HistoryGrouping } from "../../domain/types";
import { qk } from "../queryKeys";
import { api } from "../tauri";
import { startOfUtcDay } from "../time";

/**
 * Fetch the grouped History rollup and daily summary counts in one IPC call.
 *
 * As with `useActivities`, a range that includes today keeps arriving, so it
 * gets a short stale time and a poll. `to` stays day-aligned, so the query key
 * does not churn while today is open.
 */
export function rangeUsageOptions(
  from: number, to: number, filter: string, includeBlacklisted: boolean, grouping: HistoryGrouping,
) {
  const spansToday = to > startOfUtcDay(Date.now());

  return queryOptions({
    queryKey: qk.historyUsage(from, to, filter, includeBlacklisted, grouping),
    queryFn: async () => ({
      ...await api.historyUsage(from, to, filter, includeBlacklisted, grouping),
      range: { from, to },
      grouping,
    }),
    enabled: to > from,
    staleTime: spansToday ? 30_000 : 60_000,
    refetchInterval: 60_000,
    networkMode: "always",
    retry: false,
    // The previous chart and tiles keep their own range and grouping while dimmed.
    placeholderData: (previous, query) => {
      return query?.queryKey[3] === filter && query.queryKey[4] === includeBlacklisted ? previous : undefined;
    },
  });
}

export function useRangeUsage(
  from: number, to: number, filter: string, includeBlacklisted: boolean, grouping: HistoryGrouping,
) {
  return useQuery(rangeUsageOptions(from, to, filter, includeBlacklisted, grouping));
}

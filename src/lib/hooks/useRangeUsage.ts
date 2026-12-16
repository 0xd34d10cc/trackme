import { queryOptions, useQuery } from "@tanstack/react-query";
import { qk } from "../queryKeys";
import { api } from "../tauri";
import { startOfUtcDay } from "../time";

/**
 * Fetch the per-(day, exe) rollup for a range — one IPC call for however many
 * days it spans, because the aggregation happens in DuckDB.
 *
 * As with `useActivities`, a range that includes today keeps arriving, so it
 * gets a short stale time and a poll; a finished range never changes and is
 * cached forever. `to` stays day-aligned (never `Date.now()`), so the query key
 * does not churn while today is open.
 */
export function rangeUsageOptions(from: number, to: number, filter: string, includeBlacklisted: boolean) {
  const spansToday = to > startOfUtcDay(Date.now());

  return queryOptions({
    queryKey: qk.usageDaily(from, to, filter, includeBlacklisted),
    queryFn: async () => ({ ...await api.usageDaily(from, to, filter, includeBlacklisted), range: { from, to } }),
    enabled: to > from,
    staleTime: spansToday ? 30_000 : 60_000,
    refetchInterval: 60_000,
    networkMode: "always",
    retry: false,
    // Retain the previous range while loading only if its filter still matches.
    placeholderData: (previous, query) => {
      return query?.queryKey[3] === filter && query.queryKey[4] === includeBlacklisted ? previous : undefined;
    },
  });
}

export function useRangeUsage(from: number, to: number, filter: string, includeBlacklisted: boolean) {
  return useQuery(rangeUsageOptions(from, to, filter, includeBlacklisted));
}

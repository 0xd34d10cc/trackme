import { useColorScheme } from "@mui/material/styles";
import { useMemo } from "react";
import type { HistoryGrouping } from "../../domain/types";
import type { ColorMode } from "../palette";
import type { RangeUsage } from "../tauri";
import type { DayWindow } from "../time";
import { useRangeUsage } from "./useRangeUsage";

export interface RangeModel extends RangeUsage {
  range: DayWindow;
  grouping: HistoryGrouping;
  mode: ColorMode;
}

export function useRangeModel(
  range: DayWindow, filter: string, includeBlacklisted: boolean, grouping: HistoryGrouping,
) {
  const query = useRangeUsage(range.from, range.to, filter, includeBlacklisted, grouping);
  const scheme = useColorScheme();
  const mode: ColorMode = scheme?.mode === "light" ? "light" : "dark";
  const model = useMemo<RangeModel | null>(
    () => query.data ? { ...query.data, mode } : null,
    [query.data, mode],
  );
  return {
    model,
    hasActivity: query.data?.hasActivity ?? false,
    filterApplied: query.data?.filterApplied,
    isPlaceholder: query.isPlaceholderData,
    error: query.error,
    refetch: query.refetch,
  };
}

import { Alert, Box, Button, Chip, FormControlLabel, MenuItem, Stack, Switch, TextField } from "@mui/material";
import { useQueryClient } from "@tanstack/react-query";
import { useMemo, useRef, useState } from "react";
import { useUi } from "../../app/store";
import { ChartContainer } from "../../components/ChartContainer";
import { IncludeBlacklistedSwitch } from "../../components/IncludeBlacklistedSwitch";
import { historyCsv } from "../../domain/csv";
import { busiestPeriod, historyPeriods, periodAppStacks } from "../../domain/history";
import type { HistoryGrouping } from "../../domain/types";
import { OTHER_LABEL } from "../../lib/appIdentity";
import { useRangeModel, type RangeModel } from "../../lib/hooks/useRangeModel";
import { rangeUsageOptions } from "../../lib/hooks/useRangeUsage";
import { ExportCsvButton } from "../export/ExportCsvButton";
import { HistoryChart } from "./HistoryChart";
import { RangeBody } from "./RangeBody";
import { RangeSummaryTiles } from "./RangeSummaryTiles";

/** How many applications each bar breaks out before folding the rest into "Other". */
const STACK_TOP_N = 5;
const GAMES_FILTER = "games";

/**
 * UC-05: how computer usage changes over the selected range.
 *
 * Each period is a stacked bar broken down by the busiest applications, and
 * clicking a segment focuses the chart and summary tiles on that application.
 * The chip in the card header and clicking the segment again clear it.
 * Double-clicking opens Daily on the first in-range day of the period.
 */
export function HistoryView() {
  const range = useUi((state) => state.range);
  const filteredApp = useUi((state) => state.overviewApp);
  const setFilteredApp = useUi((state) => state.setOverviewApp);
  const filter = useUi((state) => state.historyFilter);
  const setFilter = useUi((state) => state.setHistoryFilter);
  const grouping = useUi((state) => state.historyGrouping);
  const setGrouping = useUi((state) => state.setHistoryGrouping);
  const includeBlacklisted = useUi((state) => state.includeBlacklisted);
  const openDay = useUi((state) => state.openDay);

  const client = useQueryClient();
  const [draft, setDraft] = useState(filter);
  const [filterError, setFilterError] = useState<string>();
  const [applying, setApplying] = useState(false);
  const request = useRef(0);
  const state = useRangeModel(range, filter, includeBlacklisted, grouping);
  const { model } = state;
  const exportTotals = filteredApp === null ? model?.totals : model?.apps[filteredApp];
  const showingGames = filter.toLowerCase() === GAMES_FILTER && state.filterApplied === true;
  const noMatches = filter !== "" && state.hasActivity && !model?.hasData;

  async function applyFilter(expression: string) {
    const next = expression.trim();
    const id = ++request.current;
    setDraft(next);
    setFilterError(undefined);
    setApplying(true);
    try {
      await client.fetchQuery(rangeUsageOptions(range.from, range.to, next, includeBlacklisted, grouping));
      const current = useUi.getState();
      if (id === request.current && current.includeBlacklisted === includeBlacklisted &&
          current.range.from === range.from && current.range.to === range.to) {
        setFilter(next);
      }
    } catch (error) {
      if (id === request.current) setFilterError(error instanceof Error ? error.message : String(error));
    } finally {
      if (id === request.current) setApplying(false);
    }
  }

  return (
    <Stack sx={{ height: "100%", minHeight: 0 }}>
      <Box component="form" onSubmit={(event) => { event.preventDefault(); void applyFilter(draft); }}
        sx={{ px: 1.5, pt: 0.5, display: "flex", gap: 1, alignItems: "center", flexWrap: "wrap" }}>
        <TextField size="small" label="Tag filter" value={draft} error={!!filterError}
          onChange={(event) => setDraft(event.target.value)} placeholder="games AND productivity" />
        <Button size="small" type="submit" disabled={applying}>{applying ? "Applying…" : "Apply"}</Button>
        <FormControlLabel
          sx={{ ml: 0 }}
          label="Games only"
          control={
            <Switch size="small" checked={filter.toLowerCase() === GAMES_FILTER}
              onChange={(_, checked) => void applyFilter(checked ? GAMES_FILTER : "")} />
          }
        />
        <IncludeBlacklistedSwitch />
        <TextField select size="small" label="Group by" value={grouping} sx={{ minWidth: 110 }}
          onChange={(event) => setGrouping(event.target.value as HistoryGrouping)}>
          <MenuItem value="day">Day</MenuItem>
          <MenuItem value="week">Week</MenuItem>
          <MenuItem value="month">Month</MenuItem>
        </TextField>
        {model && (
          <ExportCsvButton
            range={model.range}
            grouping={model.grouping}
            disabled={!!state.error || state.isPlaceholder || applying || !exportTotals?.activeMs}
            getCsv={() => historyCsv(
              model.apps, historyPeriods(model.range.from, model.range.to, model.grouping), filteredApp,
            )}
          />
        )}
      </Box>
      {filterError && (
        <Alert severity="warning" sx={{ mx: 1.5 }}>{filterError}</Alert>
      )}
      <Box sx={{ flex: "1 1 0", minHeight: 0 }}>
        <RangeBody
          state={state}
          emptyTitle={noMatches ? "No activity matches this filter" : "No visible activity in this range"}
          emptyDescription={noMatches ? "Change the tag filter or choose another range."
            : "Choose another range or include blacklisted activity."}
        >
          {(currentModel) => (
            <HistoryBody
              model={currentModel}
              dimmed={state.isPlaceholder}
              filteredApp={filteredApp}
              gamesOnly={showingGames}
              filtered={state.filterApplied === true}
              onSelectApp={setFilteredApp}
              onOpenDay={openDay}
            />
          )}
        </RangeBody>
      </Box>
    </Stack>
  );
}

/**
 * The chart and its summary tiles, sharing one derived stack.
 *
 * A component rather than markup inside the render prop because deriving the
 * stack is a hook. The "Most active" and "Applications" tiles read that stack.
 */
function HistoryBody({
  model,
  dimmed,
  filteredApp,
  gamesOnly,
  filtered,
  onSelectApp,
  onOpenDay,
}: {
  model: RangeModel;
  dimmed: boolean;
  filteredApp: string | null;
  gamesOnly: boolean;
  filtered: boolean;
  onSelectApp: (app: string | null) => void;
  onOpenDay: (ms: number) => void;
}) {
  const periods = useMemo(() => historyPeriods(model.range.from, model.range.to, model.grouping),
    [model.range, model.grouping]);
  const stacks = useMemo(() => periodAppStacks(model.apps, periods, STACK_TOP_N, filteredApp),
    [model.apps, periods, filteredApp]);

  // The chart's segment count, minus the "Other" roll-up — which stands for
  // several applications and so is not one of them.
  const appCount = useMemo(
    () => stacks.series.filter((entry) => entry.app !== OTHER_LABEL).length,
    [stacks],
  );

  // `stacks.totals` is the whole range unfiltered, or the selected
  // application's own series when filtered — so this follows the focus.
  const busiest = useMemo(() => busiestPeriod(stacks), [stacks]);

  return (
    <Stack spacing={1.5} sx={{ height: "100%", minHeight: 0, p: 1.5 }}>
      <RangeSummaryTiles
        model={model}
        app={filteredApp}
        gamesOnly={gamesOnly}
        filtered={filtered}
        appCount={appCount}
        busiest={busiest}
      />
      <ChartContainer
        title={filteredApp === null ? "Activity over time" : `Activity over time — ${filteredApp}`}
        height="100%"
        dimmed={dimmed}
        action={
          filteredApp === null ? undefined : (
            <Chip
              size="small"
              variant="outlined"
              color="primary"
              label={filteredApp}
              title="Clear the filter"
              onDelete={() => onSelectApp(null)}
            />
          )
        }
      >
        <HistoryChart
          key={model.grouping}
          stacks={stacks}
          grouping={model.grouping}
          mode={model.mode}
          filteredApp={filteredApp}
          onSelectApp={onSelectApp}
          onOpenDay={onOpenDay}
        />
      </ChartContainer>
    </Stack>
  );
}

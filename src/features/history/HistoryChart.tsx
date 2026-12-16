import { Box } from "@mui/material";
import { useTheme } from "@mui/material/styles";
import type { EChartsCoreOption, EChartsType } from "echarts/core";
import { useCallback, useMemo, useRef, type MouseEvent } from "react";
import { EChart } from "../../components/EChart";
import type { PeriodStacks } from "../../domain/history";
import type { HistoryGrouping } from "../../domain/types";
import { OTHER_LABEL } from "../../lib/appIdentity";
import { formatDayShort, formatDuration, formatPercent, formatPeriodLabel } from "../../lib/format";
import { appColor, chromeFor, neutralColor, type ColorMode } from "../../lib/palette";
import { esc, tooltipStyle } from "./chartTheme";

interface ClickParams {
  componentType?: string;
  seriesName?: string;
  seriesType?: string;
  value?: [periodIndex: number, durationMs: number];
  color?: string;
}

/** Render the current History periods and open Daily from any plot column. */
export function HistoryChart({
  stacks,
  grouping,
  mode,
  filteredApp,
  onSelectApp,
  onOpenDay,
}: {
  stacks: PeriodStacks;
  grouping: HistoryGrouping;
  mode: ColorMode;
  filteredApp: string | null;
  onSelectApp: (app: string | null) => void;
  onOpenDay: (ms: number) => void;
}) {
  const fontFamily = useTheme().typography.fontFamily;
  const hoveredSeries = useRef<string | null>(null);
  const chartRef = useRef<EChartsType | null>(null);
  const onChartReady = useCallback((chart: EChartsType) => {
    chartRef.current = chart;
  }, []);

  const option = useMemo<EChartsCoreOption>(() => {
    const chrome = chromeFor(mode);
    const labels = stacks.periods.map(({ from }) => formatDayShort(from));
    const zoomed = stacks.periods.length > 60;

    const series: EChartsCoreOption[] = stacks.series.map((entry) => {
      const data: [number, number][] = [];
      for (const [index, value] of entry.values.entries()) {
        if (value > 0) data.push([index, value]);
      }
      return {
        name: entry.app,
        type: "bar",
        stack: "active",
        barMaxWidth: 20,
        // Sparse points keep a long range's legend from multiplying the plot
        // work. The explicit ordinal preserves the gaps in each series.
        encode: { x: 0, y: 1 },
        itemStyle: {
          color: entry.app === OTHER_LABEL ? neutralColor(mode) : appColor(entry.app, mode),
        },
        data,
      };
    });

    return {
      animation: false,
      backgroundColor: "transparent",
      grid: { left: 4, right: 12, top: 34, bottom: zoomed ? 46 : 24, containLabel: true },
      legend: {
        // The per-period selection makes for many series, so scroll rather than wrap.
        type: "scroll",
        top: 0,
        left: 0,
        right: 0,
        itemWidth: 12,
        itemHeight: 8,
        itemGap: 8,
        // The scroll legend clips to its measured bounds. Reserve extra
        // line height for glyphs that extend above the default canvas metrics.
        textStyle: { color: chrome.muted, fontFamily, fontSize: 12, lineHeight: 20 },
      },
      xAxis: {
        type: "category",
        data: labels,
        axisTick: { show: false },
        axisLine: { lineStyle: { color: chrome.axis } },
        axisLabel: { color: chrome.muted, fontSize: 11, hideOverlap: true },
      },
      yAxis: {
        type: "value",
        axisLabel: {
          color: chrome.muted,
          fontSize: 11,
          formatter: (value: number) => formatDuration(value),
        },
        splitLine: { lineStyle: { color: chrome.grid } },
      },
      dataZoom: zoomed
        ? [
            { type: "inside", xAxisIndex: 0 },
            {
              type: "slider",
              xAxisIndex: 0,
              height: 16,
              bottom: 2,
              borderColor: chrome.grid,
              fillerColor: "rgba(137,135,129,0.15)",
              handleStyle: { color: chrome.axis },
              textStyle: { color: chrome.muted, fontSize: 10 },
            },
          ]
        : [{ type: "inside", xAxisIndex: 0 }],
      tooltip: {
        // Axis-triggered, so the whole column responds — but the formatter
        // narrows to a single activity when the cursor is actually on a
        // segment, which is what gives the "item over the bar, axis beside it"
        // behaviour from one tooltip.
        trigger: "axis",
        renderMode: "html",
        ...tooltipStyle(mode),
        formatter: (params: ClickParams[]) => {
          const index = params[0]?.value?.[0];
          if (index === undefined) return "";
          const period = stacks.periods[index];
          if (!period) return "";
          const heading = `<div style="opacity:0.75;margin-bottom:4px">${esc(
            formatPeriodLabel(period.from, period.to),
          )}</div>`;

          const hovered = hoveredSeries.current;
          const focused =
            hovered === null ? undefined : params.find((param) => param.seriesName === hovered);

          if (focused !== undefined) {
            const value = focused.value?.[1] ?? 0;
            const total = stacks.totals[index] ?? 0;
            return [
              heading,
              `<div style="font-weight:600;font-size:13px">${esc(focused.seriesName ?? "")}</div>`,
              `<div style="font-weight:600;margin-top:2px">${formatDuration(value)}</div>`,
              `<div style="opacity:0.75">${formatPercent(
                total > 0 ? value / total : 0,
              )} of the ${grouping}</div>`,
            ].join("");
          }

          // On the column but not on a segment: summarise the whole bar.
          const rowsHtml = params
            .filter((param) => param.seriesType === "bar" && (param.value?.[1] ?? 0) > 0)
            .map(
              (param) =>
                `<div><span style="display:inline-block;width:8px;height:8px;border-radius:2px;background:${
                  param.color
                };margin-right:6px"></span>${esc(param.seriesName ?? "")}&nbsp;<b>${formatDuration(
                  param.value?.[1] ?? 0,
                )}</b></div>`,
            );
          const total = `<div style="opacity:0.75;margin-top:3px">Total ${formatDuration(
            stacks.totals[index] ?? 0,
          )}</div>`;
          return heading + rowsHtml.join("") + total;
        },
      },
      series,
    };
  }, [stacks, mode, grouping, fontFamily]);

  const onEvents = useMemo(
    () => ({
      // zrender fires `mouseout` before `mouseover` when the hovered element
      // changes, so tracking both leaves the ref on the series under the
      // cursor. `globalout` covers leaving the canvas while still on one.
      mouseover: (params: ClickParams) => {
        if (params.componentType === "series" && params.seriesName !== undefined) {
          hoveredSeries.current = params.seriesName;
        }
      },
      mouseout: () => {
        hoveredSeries.current = null;
      },
      globalout: () => {
        hoveredSeries.current = null;
      },
      click: (params: ClickParams) => {
        // Only a bar segment selects; "Other" is a roll-up, not an application.
        if (params.seriesType !== "bar" || params.seriesName === undefined) {
          return;
        }
        if (params.seriesName === OTHER_LABEL) {
          return;
        }
        onSelectApp(params.seriesName === filteredApp ? null : params.seriesName);
      },
    }),
    [filteredApp, onSelectApp],
  );

  // ECharts' item event requires a segment under the cursor. Resolve the
  // clicked plot column directly so empty periods work, including after zoom.
  const handleDoubleClick = useCallback((event: MouseEvent<HTMLDivElement>) => {
    const chart = chartRef.current;
    if (!chart) return;
    const rect = chart.getDom().getBoundingClientRect();
    const point = [event.clientX - rect.left, event.clientY - rect.top];
    if (!chart.containPixel({ gridIndex: 0 }, point)) return;
    const index = chart.convertFromPixel({ xAxisIndex: 0 }, point[0]!);
    const period = stacks.periods[index];
    if (period) onOpenDay(period.from);
  }, [onOpenDay, stacks.periods]);

  return (
    <Box sx={{ height: "100%" }} onDoubleClick={handleDoubleClick}>
      <EChart option={option} height="100%" onEvents={onEvents} onChartReady={onChartReady} />
    </Box>
  );
}

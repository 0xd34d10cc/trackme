import { Button } from "@mui/material";
import type { HistoryGrouping } from "../../domain/types";
import type { DayWindow } from "../../lib/time";

function date(ms: number): string {
  return new Date(ms).toISOString().slice(0, 10);
}

export function ExportCsvButton({
  range,
  grouping,
  disabled,
  getCsv,
}: {
  range: DayWindow;
  grouping?: HistoryGrouping;
  disabled: boolean;
  getCsv: () => string;
}) {
  function download() {
    const name = grouping
      ? `history-${grouping}-${date(range.from)}-${date(range.to - 1)}`
      : `daily-${date(range.from)}`;
    // Only build the CSV on demand. The BOM lets Excel detect UTF-8 on Windows.
    const file = new Blob(["\uFEFF", getCsv()], { type: "text/csv;charset=utf-8" });
    const link = document.createElement("a");
    link.download = `trackme-${name}.csv`;
    link.href = URL.createObjectURL(file);
    link.click();
    // Let the WebView start reading the blob before releasing it.
    setTimeout(() => URL.revokeObjectURL(link.href), 1_000);
  }

  return (
    <Button
      type="button"
      size="small"
      variant="outlined"
      sx={{ ml: "auto" }}
      disabled={disabled}
      onClick={download}
      title={grouping ? "Export active time per application and period" : "Export daily intervals including window titles"}
    >
      Export CSV
    </Button>
  );
}

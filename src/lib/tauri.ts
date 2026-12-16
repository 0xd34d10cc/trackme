import { invoke } from "@tauri-apps/api/core";
import type { ActivityEntry, DailyUsageRow } from "../domain/types";
import { MOCK_CONFIG, mockActiveDates, mockSelect, mockUsageDaily } from "./mock";

/** The config JSON shape, mirroring Rust's `Config` (matchers is `flatten`ed). */
export interface Config {
  storage: { location: string | null };
  blacklist: string[];
  matchers: Array<{ name: string; matcher: string }>;
  tagRules?: Array<{ name: string; matcher: string; exeBasename?: string }>;
  historyTitleNormalizers?: Array<{ exeBasename: string; pattern: string; replacement: string }>;
}

export interface DayUsage {
  entries: ActivityEntry[];
  hiddenMs: number;
}

export interface RangeUsage {
  rows: DailyUsageRow[];
  hasActivity: boolean;
  filterApplied: boolean;
}

/**
 * The only place `invoke` is called. Everything above this module works with
 * plain typed functions, which keeps the command surface in one file and lets
 * the browser build fall back to fixtures.
 */
function inTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export const api = {
  /** Activity rows overlapping [from, to). */
  async select(from: number, to: number, includeBlacklisted: boolean): Promise<DayUsage> {
    if (!inTauri()) {
      return { entries: mockSelect(from, to), hiddenMs: 0 };
    }
    return invoke<DayUsage>("select", { from, to, includeBlacklisted });
  },

  /**
   * Per (UTC day, exe) recorded duration over [from, to). Idle is the row with
   * `exe === "idle"`. One round trip serves a whole range, however long.
   */
  async usageDaily(from: number, to: number, filter: string, includeBlacklisted: boolean): Promise<RangeUsage> {
    if (!inTauri()) {
      if (filter) throw new Error("Tag filtering is available in the desktop app.");
      const rows = mockUsageDaily(from, to);
      return { rows, hasActivity: rows.length > 0, filterApplied: false };
    }
    return invoke<RangeUsage>("usage_daily", { from, to, filter, includeBlacklisted });
  },

  /** UTC-midnight epoch ms for every day that has recorded activity. */
  async activeDates(): Promise<number[]> {
    if (!inTauri()) {
      return mockActiveDates();
    }
    return invoke<number[]>("active_dates");
  },

  async getConfig(): Promise<Config> {
    if (!inTauri()) {
      return MOCK_CONFIG;
    }
    return invoke<Config>("get_config");
  },

  /**
   * Note: the Rust `set_config` only swaps the in-memory config — it does not
   * write `config.json`, so changes do not survive a restart yet.
   */
  async setConfig(next: Config): Promise<void> {
    if (!inTauri()) {
      return;
    }
    await invoke("set_config", { new: next });
  },
};

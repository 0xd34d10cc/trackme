mod tagged;

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveDateTime};
use duckdb::{params, Connection};

use crate::activity::Entry;
use crate::analytics::{DayUsage, HistoryGrouping, RangeUsage, TagFilter};
use crate::game_catalog::{self, GAMES_TAG};
use crate::tagger::ActivityTags;
use tagged::{Key, Query};

pub struct Storage {
    // Each connection is Send but !Sync. Separate reader and writer locks let
    // DuckDB scan a consistent analytical snapshot without blocking appends.
    writer: Arc<Mutex<Connection>>,
    reader: Arc<Mutex<Reader>>,
    seen: Arc<Mutex<HashSet<Key>>>,
    engine: Arc<ActivityTags>,
    normalized: Arc<OnceLock<Result<(), String>>>,
    writes: Arc<Mutex<Writes>>,
}

struct Reader {
    connection: Connection,
    transient_range: Option<(i64, i64)>,
    prepared: Option<PreparedHistory>,
}

struct PreparedHistory {
    query: Query,
    generation: u64,
    prepared_at: Instant,
}

#[derive(Default)]
struct Writes {
    generation: u64,
    windows: VecDeque<(u64, i64, i64)>,
}

impl Writes {
    fn record(&mut self, begin: i64, end: i64) {
        self.generation += 1;
        self.windows.push_back((self.generation, begin, end));
        if self.windows.len() > 4096 {
            self.windows.pop_front();
        }
    }

    fn overlaps_since(&self, generation: u64, from: i64, to: i64) -> bool {
        self.windows
            .front()
            .is_some_and(|&(oldest, _, _)| generation < oldest - 1)
            || self
                .windows
                .iter()
                .rev()
                .take_while(|(written, _, _)| *written > generation)
                .any(|(_, begin, end)| *begin < to && *end > from)
    }
}

impl Reader {
    fn prepare_transient_range(&mut self, query: &Query) -> anyhow::Result<()> {
        let range = (query.from, query.to);
        if query.uses_transient_tags() && self.transient_range != Some(range) {
            self.connection
                .execute("delete from transient_activity_tags", [])?;
            self.transient_range = Some(range);
        }
        Ok(())
    }
}

impl Storage {
    pub fn open(location: PathBuf, engine: Arc<ActivityTags>) -> anyhow::Result<Self> {
        Self::with_connection(Connection::open(location)?, engine)
    }

    fn with_connection(connection: Connection, engine: Arc<ActivityTags>) -> anyhow::Result<Self> {
        connection.execute_batch(include_str!("settings.sql"))?;
        connection.execute_batch(include_str!("create_table.sql"))?;
        tagged::setup(&connection)?;
        connection.execute(
            "delete from activity_tags where revision <> ?",
            [&engine.revision],
        )?;
        let reader = connection.try_clone()?;
        tagged::setup_reader(&reader)?;
        let mut backfill = connection.try_clone()?;
        let normalized = Arc::new(OnceLock::new());
        let status = normalized.clone();
        let rules = engine.clone();
        std::thread::Builder::new()
            .name("trackme-title-backfill".to_owned())
            .spawn(move || {
                let result = tagged::backfill_titles(&mut backfill, &rules)
                    .map_err(|error| format!("Title preparation failed: {error:#}"));
                let _ = status.set(result);
            })?;
        Ok(Self {
            writer: Arc::new(Mutex::new(connection)),
            reader: Arc::new(Mutex::new(Reader {
                connection: reader,
                transient_range: None,
                prepared: None,
            })),
            seen: Arc::new(Mutex::new(HashSet::new())),
            engine,
            normalized,
            writes: Arc::new(Mutex::new(Writes::default())),
        })
    }

    async fn read<T: Send + 'static>(
        &self,
        query: Query,
        run: fn(&Query, &Connection, &ActivityTags) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let writer = self.writer.clone();
        let reader = self.reader.clone();
        let engine = self.engine.clone();
        let normalized = self.normalized.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if query.uses_normalization() {
                normalized
                    .wait()
                    .as_ref()
                    .map_err(|error| anyhow::anyhow!("{error}"))?;
            }
            let mut reader = reader.lock().unwrap();
            reader.prepare_transient_range(&query)?;
            query.run(&mut reader.connection, &writer, &engine, |connection| {
                run(&query, connection, &engine)
            })
        })
        .await?
    }

    async fn history(&self, query: Query, grouping: HistoryGrouping) -> anyhow::Result<RangeUsage> {
        let writer = self.writer.clone();
        let reader = self.reader.clone();
        let writes = self.writes.clone();
        let engine = self.engine.clone();
        let normalized = self.normalized.clone();
        tauri::async_runtime::spawn_blocking(move || {
            if query.uses_normalization() {
                normalized
                    .wait()
                    .as_ref()
                    .map_err(|error| anyhow::anyhow!("{error}"))?;
            }
            let mut reader = reader.lock().unwrap();
            let generation = {
                let writes = writes.lock().unwrap();
                // Reuse a snapshot across rapid filter changes. Refresh a dirty
                // snapshot at the normal History refresh cadence.
                if let Some(prepared) = &reader.prepared {
                    if prepared.query.covers(&query)
                        && (prepared.prepared_at.elapsed() < Duration::from_secs(30)
                            || !writes.overlaps_since(prepared.generation, query.from, query.to))
                    {
                        drop(writes);
                        return query.prepared_history(&reader.connection, grouping);
                    }
                }
                writes.generation
            };
            let preparation = query.preparation(&engine);
            reader.prepare_transient_range(&preparation)?;
            preparation.run(&mut reader.connection, &writer, &engine, |connection| {
                preparation.prepare_rollup(connection, &engine)
            })?;
            reader.prepared = Some(PreparedHistory {
                query: preparation,
                generation,
                prepared_at: Instant::now(),
            });
            query.prepared_history(&reader.connection, grouping)
        })
        .await?
    }
}

#[async_trait]
impl super::Storage for Storage {
    async fn store(&self, entry: Entry) -> anyhow::Result<()> {
        let writer = self.writer.clone();
        let seen = self.seen.clone();
        let engine = self.engine.clone();
        let writes = self.writes.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let normalized_title =
                engine.normalized_title(&entry.activity.exe, &entry.activity.title);
            let writer = writer.lock().unwrap();
            let begin = entry.begin.and_utc().timestamp_millis();
            let end = entry.end.and_utc().timestamp_millis();
            writer
                .prepare_cached(include_str!("insert_activity.sql"))?
                .execute(params![
                    begin,
                    end,
                    entry.activity.pid,
                    entry.activity.exe,
                    entry.activity.title,
                    normalized_title,
                ])?;
            writes.lock().unwrap().record(begin, end);
            // Recording has already committed. A failed derived insert can be
            // repaired from the activity on the next analytical request.
            if let Err(error) = tagged::record_assignments(
                &writer,
                &engine,
                &mut seen.lock().unwrap(),
                &entry.activity.exe,
                normalized_title,
            ) {
                eprintln!("Could not prepare activity tags: {error:#}");
            }
            Ok(())
        })
        .await?
    }

    async fn select(
        &self,
        from: NaiveDateTime,
        to: NaiveDateTime,
        include_blacklisted: bool,
    ) -> anyhow::Result<DayUsage> {
        self.read(
            Query::new(
                &self.engine,
                from.and_utc().timestamp_millis(),
                to.and_utc().timestamp_millis(),
                None,
                include_blacklisted,
            ),
            Query::day,
        )
        .await
    }

    async fn active_dates(&self) -> anyhow::Result<Vec<NaiveDate>> {
        let reader = self.reader.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let reader = reader.lock().unwrap();
            let mut statement = reader
                .connection
                .prepare_cached(include_str!("select_active_dates.sql"))?;
            let rows = statement.query_map([], |row| {
                let begin: i64 = row.get(0)?;
                Ok(DateTime::from_timestamp_millis(begin).unwrap().date_naive())
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await?
    }

    async fn history_usage(
        &self,
        from: NaiveDateTime,
        to: NaiveDateTime,
        filter: Option<TagFilter>,
        include_blacklisted: bool,
        grouping: HistoryGrouping,
    ) -> anyhow::Result<RangeUsage> {
        if let Some(filter) = &filter {
            for tag in &filter.tags {
                anyhow::ensure!(self.engine.known_tag(tag), "Unknown tag: {tag}");
                anyhow::ensure!(
                    tag != GAMES_TAG || game_catalog::embedded_catalog().is_some(),
                    "Game catalog unavailable"
                );
            }
        }
        self.history(
            Query::new(
                &self.engine,
                from.and_utc().timestamp_millis(),
                to.and_utc().timestamp_millis(),
                filter,
                include_blacklisted,
            ),
            grouping,
        )
        .await
    }

    fn tag_revision(&self) -> &str {
        &self.engine.revision
    }
}

#[cfg(test)]
mod tests {
    use super::{ActivityTags, Query};
    use crate::config::Config;
    use std::sync::Arc;

    fn query_usage_daily(
        connection: &Connection,
        from: i64,
        to: i64,
    ) -> anyhow::Result<Vec<(i64, String, i64)>> {
        let config: Config = serde_json::from_str(r#"{"storage":{}}"#)?;
        let engine = ActivityTags::new(Arc::new(config))?;
        Ok(period_rows(
            &Query::new(&engine, from, to, None, true).history(connection, &engine)?,
        ))
    }
    use crate::analytics::{ActivityTotals, HistoryGrouping, RangeUsage};
    use duckdb::{params, Connection};

    #[test]
    #[ignore = "synthetic History benchmark"]
    fn benchmark_warm_history() {
        use crate::{
            activity::{Activity, Entry},
            analytics::TagFilter,
            storage::Storage as _,
        };
        use chrono::DateTime;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};

        let connection = seeded(&[]);
        let temp = std::env::temp_dir().join(format!("trackme-history-{}", std::process::id()));
        connection
            .execute_batch(&format!(
                "set temp_directory = '{}'",
                temp.display().to_string().replace('\'', "''")
            ))
            .unwrap();
        connection
            .execute_batch(
                "insert into activities
            select i * 31968, i * 31968 + 22000, 1,
                'C:/apps/' || (i % 160) || '.exe',
                'Document ' || ((i // 160) % 230) || ' (' || i || ')',
                case when i % 160 = 0 then 'Document ' || ((i // 160) % 230) end
            from range(1000000) r(i)",
            )
            .unwrap();
        let config: Config = serde_json::from_str(r#"{
            "storage": {},
            "tagRules": [
                {"name":"productivity", "matcher":"exe contains 'C:/apps/'"},
                {"name":"project", "exeBasename":"0.exe", "matcher":"title contains 'Document 2'"},
                {"name":"blacklisted", "matcher":"exe ends with '/159.exe'"}
            ],
            "historyTitleNormalizers":[{"exeBasename":"0.exe", "pattern":" \\(\\d+\\)$", "replacement":""}]
        }"#).unwrap();
        let engine = Arc::new(ActivityTags::new(Arc::new(config)).unwrap());
        let storage =
            Arc::new(super::Storage::with_connection(connection, engine.clone()).unwrap());
        let time = |ms| DateTime::from_timestamp_millis(ms).unwrap().naive_utc();
        let started = Instant::now();
        tauri::async_runtime::block_on(storage.history_usage(
            time(0),
            time(370 * DAY),
            TagFilter::parse("project OR productivity").unwrap(),
            false,
            HistoryGrouping::Day,
        ))
        .unwrap();
        eprintln!(
            "first title-based query: {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );

        let recorder = storage.clone();
        let done = Arc::new(AtomicBool::new(false));
        let finish = done.clone();
        let recording = std::thread::spawn(move || {
            let mut samples = Vec::new();
            let mut i = 0;
            while !finish.load(Ordering::Relaxed) {
                let begin = 31_970_000_000 + i * 22000;
                let start = Instant::now();
                tauri::async_runtime::block_on(recorder.store(Entry {
                    begin: time(begin),
                    end: time(begin + 22000),
                    activity: Activity {
                        pid: 1,
                        exe: "C:/apps/0.exe".into(),
                        title: format!("Document 2 ({i})"),
                    },
                }))
                .unwrap();
                samples.push(start.elapsed());
                i += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            samples
        });
        let p95 = |mut samples: Vec<Duration>| {
            samples.sort_unstable();
            samples[(samples.len() * 95).div_ceil(100) - 1].as_secs_f64() * 1000.0
        };
        for days in [30, 90, 370] {
            tauri::async_runtime::block_on(storage.history_usage(
                time(0),
                time(days * DAY),
                TagFilter::parse("project OR productivity").unwrap(),
                false,
                HistoryGrouping::Day,
            ))
            .unwrap();
            let samples = (0..20)
                .map(|i| {
                    let filter = [
                        "project AND productivity",
                        "project OR (productivity AND NOT blacklisted)",
                    ][i % 2];
                    let start = Instant::now();
                    let result = tauri::async_runtime::block_on(storage.history_usage(
                        time(0),
                        time(days * DAY),
                        TagFilter::parse(filter).unwrap(),
                        false,
                        HistoryGrouping::Day,
                    ))
                    .unwrap();
                    std::hint::black_box(serde_json::to_vec(&result).unwrap());
                    start.elapsed()
                })
                .collect();
            eprintln!(
                "{days} days, native query + JSON serialization p95: {:.1} ms",
                p95(samples)
            );
        }
        done.store(true, Ordering::Relaxed);
        eprintln!("recording p95: {:.1} ms", p95(recording.join().unwrap()));
        drop(storage);
        let _ = std::fs::remove_dir(temp);
    }

    const HOUR: i64 = 3_600_000;
    const DAY: i64 = 86_400_000;
    /// An arbitrary UTC midnight.
    const DAY0: i64 = 20_000 * DAY;

    fn seeded(rows: &[(i64, i64, &str)]) -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("create_table.sql"))
            .unwrap();
        for (begin, end, exe) in rows {
            connection
                .execute(
                    "insert into activities (begin_ms, end_ms, pid, exe, title) values (?, ?, 0, ?, 't')",
                    params![begin, end, exe],
                )
                .unwrap();
        }
        connection
    }

    fn row(period_ms: i64, app: &str, duration_ms: i64) -> (i64, String, i64) {
        (period_ms, app.to_owned(), duration_ms)
    }

    fn period_rows(result: &RangeUsage) -> Vec<(i64, String, i64)> {
        let mut rows = Vec::new();
        for (app, usage) in &result.apps {
            rows.extend(
                usage
                    .periods
                    .iter()
                    .map(|&(period, duration)| row(period, app, duration)),
            );
        }
        rows.sort_unstable();
        rows
    }

    #[test]
    fn clips_the_start_of_the_window() {
        // 08:00 -> 14:00, but the window opens at 12:00.
        let connection = seeded(&[(DAY0 + 8 * HOUR, DAY0 + 14 * HOUR, "a.exe")]);
        assert_eq!(
            query_usage_daily(&connection, DAY0 + 12 * HOUR, DAY0 + DAY).unwrap(),
            vec![row(DAY0, "a.exe", 2 * HOUR)],
        );
    }

    #[test]
    fn clips_the_end_of_the_window() {
        let connection = seeded(&[(DAY0 + 8 * HOUR, DAY0 + 14 * HOUR, "a.exe")]);
        assert_eq!(
            query_usage_daily(&connection, DAY0, DAY0 + 10 * HOUR).unwrap(),
            vec![row(DAY0, "a.exe", 2 * HOUR)],
        );
    }

    #[test]
    fn ignores_rows_outside_the_window() {
        let connection = seeded(&[(DAY0 + 8 * HOUR, DAY0 + 9 * HOUR, "a.exe")]);
        assert!(query_usage_daily(&connection, DAY0 + DAY, DAY0 + 2 * DAY)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn sums_rows_per_exe() {
        let connection = seeded(&[
            (DAY0 + HOUR, DAY0 + 2 * HOUR, "b.exe"),
            (DAY0 + 2 * HOUR, DAY0 + 5 * HOUR, "a.exe"),
            (DAY0 + 5 * HOUR, DAY0 + 6 * HOUR, "a.exe"),
        ]);
        assert_eq!(
            query_usage_daily(&connection, DAY0, DAY0 + DAY).unwrap(),
            vec![row(DAY0, "a.exe", 4 * HOUR), row(DAY0, "b.exe", HOUR),],
        );
    }

    #[test]
    fn buckets_each_day_separately() {
        let connection = seeded(&[
            (DAY0 + HOUR, DAY0 + 2 * HOUR, "a.exe"),
            (DAY0 + DAY + HOUR, DAY0 + DAY + 3 * HOUR, "a.exe"),
        ]);
        assert_eq!(
            query_usage_daily(&connection, DAY0, DAY0 + 2 * DAY).unwrap(),
            vec![row(DAY0, "a.exe", HOUR), row(DAY0 + DAY, "a.exe", 2 * HOUR),],
        );
    }

    #[test]
    fn idle_counts_as_recorded_data_but_not_active_time() {
        let connection = seeded(&[(DAY0 + HOUR, DAY0 + 3 * HOUR, "idle")]);
        let config: Config = serde_json::from_str(r#"{"storage":{}}"#).unwrap();
        let engine = ActivityTags::new(Arc::new(config)).unwrap();
        let history = Query::new(&engine, DAY0, DAY0 + DAY, None, false)
            .history(&connection, &engine)
            .unwrap();
        assert!(history.has_data && history.has_activity);
        assert!(history.apps.is_empty());
        assert_eq!(history.totals, ActivityTotals::default());
    }

    #[test]
    fn groups_the_same_prepared_range_and_counts_distinct_active_days() {
        use crate::analytics::TagFilter;
        use crate::storage::Storage as _;
        use chrono::NaiveDate;

        let date = |year, month, day| {
            NaiveDate::from_ymd_opt(year, month, day)
                .unwrap()
                .and_hms_opt(0, 0, 0)
                .unwrap()
        };
        let ms = |date: chrono::NaiveDateTime| date.and_utc().timestamp_millis();
        let from = date(2023, 12, 31); // Sunday
        let to = date(2024, 3, 2); // The opening and closing buckets are partial.
        let sun = ms(from);
        let mon = ms(date(2024, 1, 1));
        let leap = ms(date(2024, 2, 29));
        let march = ms(date(2024, 3, 1));
        let connection = seeded(&[
            (sun - HOUR, sun + HOUR, r"C:\games\play.exe"),
            (sun + HOUR, sun + 2 * HOUR, "D:/games/play.exe"),
            (sun + 2 * HOUR, sun + 3 * HOUR, "C:/work/play.exe"),
            (mon + HOUR, mon + 2 * HOUR, "C:/games/play.exe"),
            (leap, leap + HOUR, "C:/games/play.exe"),
            (leap + HOUR, leap + 2 * HOUR, "C:/games/other.exe"),
            (leap + 2 * HOUR, leap + 3 * HOUR, "idle"),
            (march + DAY - HOUR, march + DAY + HOUR, "C:/games/play.exe"),
        ]);
        let config: Config = serde_json::from_str(
            r#"{
            "storage": {},
            "tagRules":[
                {"name":"chosen","matcher":"exe contains 'games' or exe contains 'work'"},
                {"name":"blacklisted","matcher":"exe contains 'work'"}
            ]
        }"#,
        )
        .unwrap();
        let storage = super::Storage::with_connection(
            connection,
            Arc::new(ActivityTags::new(Arc::new(config)).unwrap()),
        )
        .unwrap();
        let fetch = |grouping, include_blacklisted| {
            tauri::async_runtime::block_on(storage.history_usage(
                from,
                to,
                TagFilter::parse("chosen").unwrap(),
                include_blacklisted,
                grouping,
            ))
            .unwrap()
        };

        let daily = fetch(HistoryGrouping::Day, false);
        let prepared_at = storage
            .reader
            .lock()
            .unwrap()
            .prepared
            .as_ref()
            .unwrap()
            .prepared_at;
        let weekly = fetch(HistoryGrouping::Week, false);
        let monthly = fetch(HistoryGrouping::Month, false);
        assert_eq!(
            storage
                .reader
                .lock()
                .unwrap()
                .prepared
                .as_ref()
                .unwrap()
                .prepared_at,
            prepared_at
        );

        assert_eq!(
            period_rows(&daily),
            [
                row(sun, "play.exe", 2 * HOUR),
                row(mon, "play.exe", HOUR),
                row(leap, "other.exe", HOUR),
                row(leap, "play.exe", HOUR),
                row(march, "play.exe", HOUR),
            ]
        );
        let feb_week = ms(date(2024, 2, 26));
        assert_eq!(
            period_rows(&weekly),
            [
                row(ms(date(2023, 12, 25)), "play.exe", 2 * HOUR),
                row(mon, "play.exe", HOUR),
                row(feb_week, "other.exe", HOUR),
                row(feb_week, "play.exe", 2 * HOUR),
            ]
        );
        let feb = ms(date(2024, 2, 1));
        assert_eq!(
            period_rows(&monthly),
            [
                row(ms(date(2023, 12, 1)), "play.exe", 2 * HOUR),
                row(mon, "play.exe", HOUR),
                row(feb, "other.exe", HOUR),
                row(feb, "play.exe", HOUR),
                row(march, "play.exe", HOUR),
            ]
        );
        for result in [daily, weekly, monthly] {
            assert!(result.has_data && result.has_activity && result.filter_applied);
            assert_eq!(
                result.totals,
                ActivityTotals {
                    active_ms: 6 * HOUR,
                    active_days: 4
                }
            );
            assert_eq!(
                result.apps["play.exe"].totals,
                ActivityTotals {
                    active_ms: 5 * HOUR,
                    active_days: 4
                }
            );
            assert_eq!(
                period_rows(&result).iter().map(|row| row.2).sum::<i64>(),
                result.totals.active_ms
            );
        }
        let included = fetch(HistoryGrouping::Week, true);
        assert_eq!(
            included.apps["play.exe"].totals,
            ActivityTotals {
                active_ms: 6 * HOUR,
                active_days: 4
            }
        );
    }

    #[test]
    fn cold_history_prepares_multiple_batches_of_legacy_title_tags() {
        let config: Config = serde_json::from_str(
            r#"{
            "storage": {}, "blacklist": ["private"],
            "matchers": [{"name":"private", "matcher":"title contains 'private'"}]
        }"#,
        )
        .unwrap();
        let engine = ActivityTags::new(Arc::new(config)).unwrap();
        let writer = seeded(&[]);
        super::tagged::setup(&writer).unwrap();
        writer
            .execute_batch(
                "insert into activities (begin_ms, end_ms, pid, exe, title)
            select i * 1000, (i + 1) * 1000, 1, 'mail.exe',
                  (case when i % 2 = 0 then 'private ' else 'public ' end) || i
            from range(9000) n(i)",
            )
            .unwrap();
        let mut reader = writer.try_clone().unwrap();
        super::tagged::setup_reader(&reader).unwrap();
        let query = Query::new(&engine, 0, DAY, None, false);
        let result = query
            .run(&mut reader, &std::sync::Mutex::new(writer), &engine, |db| {
                query.history(db, &engine)
            })
            .unwrap();
        assert_eq!(period_rows(&result), [row(0, "mail.exe", 4_500_000)]);
        let assigned: i64 = reader
            .query_row("select count(*) from transient_activity_tags", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(assigned, 9000);
    }

    #[test]
    fn hides_legacy_and_explicit_blacklist_tags_in_both_queries() {
        use super::tagged;
        use crate::analytics::TagFilter;
        use std::sync::Mutex;

        let config: Config = serde_json::from_str(r#"{
            "storage": {},
            "blacklist": ["private"],
            "matchers": [{"name":"private", "matcher":"title contains 'private'"}],
            "tagRules": [
                {"name":"blacklisted", "matcher":"exe == 'hidden.exe'"},
                {"name":"productivity", "matcher":"exe == 'mail.exe'"},
                {"name":"movies", "matcher":"exe == 'video.exe'"},
                {"name":"messaging", "exeBasename":"mail.exe", "matcher":"title == 'Inbox'"}
            ],
            "historyTitleNormalizers": [{"exeBasename":"mail.exe", "pattern":"^Inbox \\[\\d+\\]$", "replacement":"Inbox"}]
        }"#).unwrap();
        let engine = ActivityTags::new(Arc::new(config)).unwrap();
        let writer = seeded(&[]);
        tagged::setup(&writer).unwrap();
        for (index, exe, title) in [
            (0, "mail.exe", "Inbox [42]"),
            (1, "mail.exe", "private thread"),
            (2, "hidden.exe", "hidden"),
            (3, "video.exe", "watch"),
            (4, "notes.exe", "notes"),
        ] {
            let start = DAY0 + HOUR * index;
            writer.execute("insert into activities (begin_ms, end_ms, pid, exe, title) values (?, ?, 0, ?, ?)",
                params![start, start + HOUR, exe, title]).unwrap();
        }
        let mut reader = writer.try_clone().unwrap();
        tagged::setup_reader(&reader).unwrap();
        tagged::backfill_titles(&mut reader, &engine).unwrap();
        let writer = Mutex::new(writer);

        let default = Query::new(&engine, DAY0, DAY0 + DAY, None, false);
        let day = default
            .run(&mut reader, &writer, &engine, |db| default.day(db, &engine))
            .unwrap();
        assert_eq!(day.hidden_ms, 2 * HOUR);
        assert_eq!(
            day.entries
                .iter()
                .map(|e| e.activity.title.as_str())
                .collect::<Vec<_>>(),
            ["Inbox [42]", "watch", "notes"]
        );
        let history = default
            .run(&mut reader, &writer, &engine, |db| {
                default.history(db, &engine)
            })
            .unwrap();
        assert_eq!(
            period_rows(&history),
            [
                row(DAY0, "mail.exe", HOUR),
                row(DAY0, "notes.exe", HOUR),
                row(DAY0, "video.exe", HOUR)
            ]
        );

        let filter = TagFilter::parse("messaging and productivity or not movies").unwrap();
        let combined = Query::new(&engine, DAY0, DAY0 + DAY, filter, false);
        let history = combined
            .run(&mut reader, &writer, &engine, |db| {
                combined.history(db, &engine)
            })
            .unwrap();
        assert_eq!(
            period_rows(&history),
            [row(DAY0, "mail.exe", HOUR), row(DAY0, "notes.exe", HOUR)]
        );

        let exclude_movies = TagFilter::parse("blacklisted and not movies").unwrap();
        let opt_in = Query::new(&engine, DAY0, DAY0 + DAY, exclude_movies, true);
        let history = opt_in
            .run(&mut reader, &writer, &engine, |db| {
                opt_in.history(db, &engine)
            })
            .unwrap();
        assert_eq!(
            period_rows(&history),
            [row(DAY0, "hidden.exe", HOUR), row(DAY0, "mail.exe", HOUR)]
        );
    }

    #[test]
    fn backfill_reuses_normalized_titles_and_clears_removed_normalizers() {
        use super::tagged;

        let mut db = seeded(&[]);
        tagged::setup(&db).unwrap();
        db.execute_batch(
            "insert into activities (begin_ms,end_ms,pid,exe,title)
            values (0,1,0,'Chat.exe','Inbox (1)'), (1,2,0,'Chat.exe','Inbox (42)'),
                   (2,3,0,'Other.exe','Inbox (42)')",
        )
        .unwrap();
        let cfg = serde_json::from_str::<Config>(r#"{
            "storage": {}, "historyTitleNormalizers": [{"exeBasename":"chat.exe", "pattern":"^Inbox \\(\\d+\\)$", "replacement":"Inbox"}]
        }"#).unwrap();
        let engine = ActivityTags::new(Arc::new(cfg)).unwrap();
        tagged::backfill_titles(&mut db, &engine).unwrap();
        assert_eq!(
            db.query_row(
                "select count(*) from activities where normalized_title = 'Inbox'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            2
        );
        assert_eq!(
            db.query_row(
                "select title from activities where exe = 'Other.exe'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "Inbox (42)"
        );

        let cfg = serde_json::from_str::<Config>(r#"{"storage": {}}"#).unwrap();
        tagged::backfill_titles(&mut db, &ActivityTags::new(Arc::new(cfg)).unwrap()).unwrap();
        assert_eq!(
            db.query_row(
                "select count(normalized_title) from activities",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn upgrades_legacy_schema_and_records_one_assignment_for_normalized_variants() {
        use crate::activity::{Activity, Entry};
        use crate::storage::Storage as _;
        use chrono::DateTime;

        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("create table activities (begin_ms bigint, end_ms bigint, pid bigint, exe varchar, title varchar);
            insert into activities values (0, 1000, 1, 'chat.exe', 'Inbox (99)');").unwrap();
        let config = serde_json::from_str::<Config>(r#"{
            "storage": {}, "blacklist":["legacy"],
            "matchers":[{"name":"legacy","matcher":"exe == 'chat.exe'"}],
            "tagRules":[{"name":"inbox","exeBasename":"chat.exe","matcher":"title == 'Inbox'"}],
            "historyTitleNormalizers":[{"exeBasename":"chat.exe","pattern":"^Inbox \\(\\d+\\)$","replacement":"Inbox"}]
        }"#).unwrap();
        let storage = super::Storage::with_connection(
            conn,
            Arc::new(ActivityTags::new(Arc::new(config)).unwrap()),
        )
        .unwrap();
        let time = |ms| DateTime::from_timestamp_millis(ms).unwrap().naive_utc();
        tauri::async_runtime::block_on(async {
            for n in 1..=3 {
                storage
                    .store(Entry {
                        begin: time(n * 1000),
                        end: time((n + 1) * 1000),
                        activity: Activity {
                            pid: 1,
                            exe: "chat.exe".into(),
                            title: format!("Inbox ({n})"),
                        },
                    })
                    .await
                    .unwrap();
            }
            let result = storage
                .history_usage(
                    time(0),
                    time(5000),
                    crate::analytics::TagFilter::parse("inbox").unwrap(),
                    true,
                    HistoryGrouping::Day,
                )
                .await
                .unwrap();
            assert_eq!(period_rows(&result), [row(0, "chat.exe", 4000)]);
            let day = storage.select(time(0), time(4000), false).await.unwrap();
            assert!(day.entries.is_empty());
            assert_eq!(day.hidden_ms, 4000);

            storage
                .store(Entry {
                    begin: time(4000),
                    end: time(5000),
                    activity: Activity {
                        pid: 1,
                        exe: "chat.exe".into(),
                        title: "Inbox (100)".into(),
                    },
                })
                .await
                .unwrap();
            storage
                .reader
                .lock()
                .unwrap()
                .prepared
                .as_mut()
                .unwrap()
                .prepared_at = std::time::Instant::now() - std::time::Duration::from_secs(31);
            let refreshed = storage
                .history_usage(
                    time(0),
                    time(5000),
                    crate::analytics::TagFilter::parse("inbox").unwrap(),
                    true,
                    HistoryGrouping::Day,
                )
                .await
                .unwrap();
            assert_eq!(period_rows(&refreshed), [row(0, "chat.exe", 5000)]);
        });
        let writer = storage.writer.lock().unwrap();
        assert_eq!(
            writer
                .query_row(
                    "select count(*) from activity_tags where kind = 1",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        assert_eq!(
            writer
                .query_row(
                    "select title from activities where begin_ms = 3000",
                    [],
                    |row| row.get::<_, String>(0)
                )
                .unwrap(),
            "Inbox (3)"
        );
    }
}

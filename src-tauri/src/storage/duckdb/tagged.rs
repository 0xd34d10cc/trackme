use std::collections::{BTreeMap, BTreeSet, HashSet};

use duckdb::{params, params_from_iter, types::Value, Connection, OptionalExt};

use crate::activity::{Activity, Entry};
use crate::analytics::{ActivityTotals, DayUsage, HistoryGrouping, RangeUsage, TagFilter};
use crate::tagger::{ActivityTags, TitleNormalizer, BLACKLISTED};
use chrono::DateTime;

const EXECUTABLE: i32 = 0;
const NORMALIZED: i32 = 1;
const RAW_TITLE: i32 = 2;
const LEGACY: i32 = 3;

const TAG_COLUMNS: &str = "(
    revision varchar not null, kind integer not null, exe varchar not null,
    title_key varchar not null, tags varchar[] not null,
    primary key (revision, kind, exe, title_key)
)";
const BASENAME: &str = "translate(regexp_extract(replace(a.exe, chr(92), '/'), '[^/]+$'),
  'ABCDEFGHIJKLMNOPQRSTUVWXYZ', 'abcdefghijklmnopqrstuvwxyz')";
const OVERLAP: &str = "a.begin_ms < p.to_ms and a.end_ms > p.from_ms";
const HIDDEN: &str = "list_contains(tags, 'blacklisted')";

fn bind_list(len: usize) -> String {
    if len == 0 {
        "[]::varchar[]".to_owned()
    } else {
        format!("list_value({})", vec!["?::varchar"; len].join(", "))
    }
}

pub(super) fn setup(connection: &Connection) -> anyhow::Result<()> {
    connection.execute_batch(&format!(
        "alter table activities add column if not exists normalized_title varchar;
         create table if not exists activity_tags {TAG_COLUMNS};
         create table if not exists title_normalization (id integer primary key, rules varchar not null);"
    ))?;
    Ok(())
}

pub(super) fn setup_reader(connection: &Connection) -> anyhow::Result<()> {
    connection.execute_batch(&format!(
        "create temp table transient_activity_tags {TAG_COLUMNS}"
    ))?;
    Ok(())
}

pub(super) fn backfill_titles(
    connection: &mut Connection,
    engine: &ActivityTags,
) -> anyhow::Result<()> {
    let revision = serde_json::to_string(&(1, &engine.normalizers))?;
    let previous = connection
        .query_row(
            "select rules from title_normalization where id = 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if previous.as_deref() == Some(&revision) {
        return Ok(());
    }
    let (version, previous) = previous
        .map(|rules| serde_json::from_str::<(u32, BTreeMap<String, TitleNormalizer>)>(&rules))
        .transpose()?
        .unwrap_or_default();
    let changed: BTreeSet<_> = previous
        .keys()
        .chain(engine.normalizers.keys())
        .filter(|name| version != 1 || previous.get(*name) != engine.normalizers.get(*name))
        .collect();
    let tx = connection.transaction()?;
    if !changed.is_empty() {
        tx.execute_batch(
            "create temp table normalized_changes (exe varchar, title varchar, normalized varchar)",
        )?;
        {
            let sql = format!(
                "select distinct a.exe, coalesce(a.title, '') from activities a
                where list_contains({}, {BASENAME})",
                bind_list(changed.len())
            );
            let mut statement = tx.prepare(&sql)?;
            let mut rows =
                statement.query(params_from_iter(changed.iter().map(|name| name.as_str())))?;
            let mut output = tx.appender("normalized_changes")?;
            while let Some(row) = rows.next()? {
                let exe: String = row.get(0)?;
                let title: String = row.get(1)?;
                output.append_row(params![exe, title, engine.normalized_title(&exe, &title)])?;
            }
            output.flush()?;
        }
        tx.execute_batch(
            "update activities a set normalized_title = c.normalized
            from normalized_changes c where a.exe = c.exe and coalesce(a.title, '') = c.title
            and a.normalized_title is distinct from c.normalized;
            drop table normalized_changes",
        )?;
    }
    tx.execute(
        "insert or replace into title_normalization values (1, ?)",
        [revision],
    )?;
    tx.commit()?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) struct Key {
    kind: i32,
    exe: String,
    title: String,
}

fn assign_tags(engine: &ActivityTags, key: &Key) -> BTreeSet<String> {
    match key.kind {
        EXECUTABLE => engine.base_tags(&key.exe),
        NORMALIZED | RAW_TITLE => engine.title_tags(&key.exe, &key.title),
        LEGACY => engine.legacy_tags(&key.exe, &key.title),
        _ => unreachable!("internal tag key kind"),
    }
}

fn insert_assignment(
    connection: &Connection,
    engine: &ActivityTags,
    key: &Key,
) -> anyhow::Result<()> {
    let exists = "select exists (select 1 from activity_tags where revision = ? and kind = ? and exe = ? and title_key = ?)";
    if !connection.prepare_cached(exists)?.query_row(
        params![engine.revision, key.kind, key.exe, key.title],
        |row| row.get::<_, bool>(0),
    )? {
        let tags = assign_tags(engine, key);
        let sql = format!(
            "insert into activity_tags values (?, ?, ?, ?, {}) on conflict do nothing",
            bind_list(tags.len())
        );
        let parameters = [
            Value::Text(engine.revision.clone()),
            Value::Int(key.kind),
            Value::Text(key.exe.clone()),
            Value::Text(key.title.clone()),
        ];
        connection.prepare_cached(&sql)?.execute(params_from_iter(
            parameters
                .into_iter()
                .chain(tags.into_iter().map(Value::Text)),
        ))?;
    }
    Ok(())
}

fn insert_assignments(
    connection: &mut Connection,
    engine: &ActivityTags,
    keys: &[Key],
    temporary: bool,
) -> anyhow::Result<()> {
    if keys.is_empty() {
        return Ok(());
    }
    let tx = connection.transaction()?;
    tx.execute_batch(
        "create temp table tag_assignment_batch
        (kind integer, exe varchar, title_key varchar, tag varchar)",
    )?;
    {
        let mut batch = tx.appender("tag_assignment_batch")?;
        for key in keys {
            let tags = assign_tags(engine, key);
            if tags.is_empty() {
                // Keep a row for an examined identity with no matching tags.
                batch.append_row(params![key.kind, key.exe, key.title, None::<&str>])?;
            } else {
                for tag in tags {
                    batch.append_row(params![key.kind, key.exe, key.title, tag])?;
                }
            }
        }
        batch.flush()?;
    }
    let table = if temporary {
        "transient_activity_tags"
    } else {
        "activity_tags"
    };
    tx.execute(
        &format!(
            "insert into {table}
        select ?::varchar, kind, exe, title_key,
            coalesce(list(tag order by tag) filter (where tag is not null), []::varchar[])
        from tag_assignment_batch group by kind, exe, title_key on conflict do nothing"
        ),
        [&engine.revision],
    )?;
    tx.execute_batch("drop table tag_assignment_batch")?;
    tx.commit()?;
    Ok(())
}

pub(super) fn record_assignments(
    connection: &Connection,
    engine: &ActivityTags,
    seen: &mut HashSet<Key>,
    exe: &str,
    normalized: Option<String>,
) -> anyhow::Result<()> {
    if exe == "idle" {
        return Ok(());
    }
    if seen.len() >= 8192 {
        seen.clear();
    }
    let base = Key {
        kind: EXECUTABLE,
        exe: exe.to_owned(),
        title: String::new(),
    };
    if !seen.contains(&base) {
        insert_assignment(connection, engine, &base)?;
        seen.insert(base);
    }
    if let Some(title) = normalized.filter(|_| engine.has_title_rules(exe)) {
        let title = Key {
            kind: NORMALIZED,
            exe: exe.to_owned(),
            title,
        };
        if !seen.contains(&title) {
            insert_assignment(connection, engine, &title)?;
            seen.insert(title);
        }
    }
    Ok(())
}

pub(super) struct Query {
    pub from: i64,
    pub to: i64,
    include_blacklisted: bool,
    filter: Option<TagFilter>,
    base: bool,
    scope: BTreeSet<String>,
    legacy: bool,
}

impl Query {
    pub fn new(
        engine: &ActivityTags,
        from: i64,
        to: i64,
        filter: Option<TagFilter>,
        include_blacklisted: bool,
    ) -> Self {
        let mut wanted = filter
            .as_ref()
            .map_or_else(BTreeSet::new, |filter| filter.tags.clone());
        if !include_blacklisted && engine.can_hide() {
            wanted.insert(BLACKLISTED.to_owned());
        }
        Self {
            from,
            to,
            include_blacklisted,
            filter,
            base: !wanted.is_empty(),
            scope: engine.scoped_exes(&wanted),
            legacy: engine.legacy_uses_title() && engine.legacy_needed(&wanted),
        }
    }

    pub fn uses_normalization(&self) -> bool {
        !self.scope.is_empty()
    }

    pub fn uses_transient_tags(&self) -> bool {
        self.uses_normalization() || self.legacy
    }

    pub fn preparation(&self, engine: &ActivityTags) -> Self {
        Self {
            from: self.from,
            to: self.to,
            include_blacklisted: true,
            filter: None,
            // A first executable-tag filter can reuse the All activity snapshot.
            base: true,
            scope: if self.uses_normalization() {
                engine.all_scoped_exes()
            } else {
                BTreeSet::new()
            },
            legacy: self.legacy,
        }
    }

    pub fn covers(&self, requested: &Self) -> bool {
        self.from == requested.from
            && self.to == requested.to
            && (self.base || !requested.base)
            && (self.legacy || !requested.legacy)
            && self.scope.is_superset(&requested.scope)
    }

    fn bounds(&self) -> String {
        format!("with bounds as (select ?::bigint as from_ms, ?::bigint as to_ms, ?::varchar as revision,
            {} as scope)", bind_list(self.scope.len()))
    }

    fn params(&self, engine: &ActivityTags) -> Vec<Value> {
        [
            Value::BigInt(self.from),
            Value::BigInt(self.to),
            Value::Text(engine.revision.clone()),
        ]
        .into_iter()
        .chain(self.scope.iter().cloned().map(Value::Text))
        .collect()
    }

    fn in_scope(&self) -> String {
        format!("list_contains(p.scope, {BASENAME})")
    }

    fn missing(&self, connection: &Connection, engine: &ActivityTags) -> anyhow::Result<Vec<Key>> {
        let mut missing = Vec::new();
        if self.base {
            self.find_missing(connection, engine, EXECUTABLE, "''", "true", &mut missing)?;
        }
        if self.uses_normalization() {
            let scoped = self.in_scope();
            self.find_missing(
                connection,
                engine,
                NORMALIZED,
                "a.normalized_title",
                &format!("a.normalized_title is not null and {scoped}"),
                &mut missing,
            )?;
            self.find_missing(
                connection,
                engine,
                RAW_TITLE,
                "coalesce(a.title, '')",
                &format!("a.normalized_title is null and {scoped}"),
                &mut missing,
            )?;
        }
        if self.legacy {
            self.find_missing(
                connection,
                engine,
                LEGACY,
                "coalesce(a.title, '')",
                "true",
                &mut missing,
            )?;
        }
        Ok(missing)
    }

    fn find_missing(
        &self,
        connection: &Connection,
        engine: &ActivityTags,
        kind: i32,
        title: &str,
        condition: &str,
        missing: &mut Vec<Key>,
    ) -> anyhow::Result<()> {
        let table = if kind < RAW_TITLE {
            "activity_tags"
        } else {
            "transient_activity_tags"
        };
        let sql = format!(
            "{}
            select distinct a.exe, {title}
            from activities a cross join bounds p
            anti join {table} k on k.revision = p.revision and k.kind = {kind}
                 and k.exe = a.exe and k.title_key = {title}
            where {OVERLAP} and a.exe <> 'idle' and ({condition})",
            self.bounds()
        );
        let mut statement = connection.prepare_cached(&sql)?;
        let parameters = self.params(engine);
        let rows = statement.query_map(params_from_iter(parameters.iter()), |row| {
            Ok(Key {
                kind,
                exe: row.get(0)?,
                title: row.get(1)?,
            })
        })?;
        for row in rows {
            missing.push(row?);
        }
        Ok(())
    }

    fn joins_and_tags(&self) -> (String, String) {
        let mut joins = String::new();
        let mut tags = Vec::new();
        if self.base {
            joins.push_str(" left join activity_tags b on b.revision = p.revision and b.kind = 0 and b.exe = a.exe and b.title_key = ''");
            tags.push("coalesce(b.tags, []::varchar[])");
        }
        if self.uses_normalization() {
            joins.push_str(&format!(" left join activity_tags n on n.revision = p.revision and n.kind = 1 and n.exe = a.exe and n.title_key = a.normalized_title and {}
                left join transient_activity_tags r on r.revision = p.revision and r.kind = 2 and r.exe = a.exe and r.title_key = coalesce(a.title, '') and a.normalized_title is null and {}", self.in_scope(), self.in_scope()));
            tags.push("coalesce(n.tags, r.tags, []::varchar[])");
        }
        if self.legacy {
            joins.push_str(" left join transient_activity_tags l on l.revision = p.revision and l.kind = 3 and l.exe = a.exe and l.title_key = coalesce(a.title, '')");
            tags.push("coalesce(l.tags, []::varchar[])");
        }
        let tags = if tags.is_empty() {
            "[]::varchar[]".to_owned()
        } else {
            tags.join(" || ")
        };
        (joins, tags)
    }

    fn tagged_rows(&self) -> String {
        let (joins, tags) = self.joins_and_tags();
        format!(
            "{}, tagged as (
            select a.begin_ms, a.end_ms, a.pid, a.exe, a.title, p.from_ms, p.to_ms,
                least(a.end_ms, p.to_ms) - greatest(a.begin_ms, p.from_ms) as duration,
                {tags} as tags
            from activities a cross join bounds p {joins} where {OVERLAP}
        )",
            self.bounds()
        )
    }

    pub fn day(&self, connection: &Connection, engine: &ActivityTags) -> anyhow::Result<DayUsage> {
        let hidden = if self.include_blacklisted {
            "false"
        } else {
            HIDDEN
        };
        let sql = format!(
            "{}\n{}",
            self.tagged_rows(),
            include_str!("select_activities.sql").replace("{hidden}", hidden)
        );
        let mut statement = connection.prepare_cached(&sql)?;
        let parameters = self.params(engine);
        let mut rows = statement.query(params_from_iter(parameters.iter()))?;
        let mut result = DayUsage::default();
        while let Some(row) = rows.next()? {
            let begin: Option<i64> = row.get(0)?;
            if let Some(begin) = begin {
                result.entries.push(Entry {
                    begin: DateTime::from_timestamp_millis(begin).unwrap().naive_utc(),
                    end: DateTime::from_timestamp_millis(row.get(1)?)
                        .unwrap()
                        .naive_utc(),
                    activity: Activity {
                        pid: row.get(2)?,
                        exe: row.get(3)?,
                        title: row.get(4)?,
                    },
                });
            } else {
                result.hidden_ms = row.get(5)?;
            }
        }
        Ok(result)
    }

    pub fn prepare_rollup(
        &self,
        connection: &Connection,
        engine: &ActivityTags,
    ) -> anyhow::Result<()> {
        let (joins, tags) = self.joins_and_tags();
        let in_scope = self.in_scope();
        let raw_title = if self.legacy {
            "a.title".to_owned()
        } else if self.uses_normalization() {
            format!("case when a.normalized_title is null and {in_scope} then a.title end")
        } else {
            "null::varchar".to_owned()
        };
        let normalized = if self.uses_normalization() {
            format!("case when {in_scope} then a.normalized_title end")
        } else {
            "null::varchar".to_owned()
        };
        let sql = format!("create or replace temp table prepared_history as {},
            clipped as (
                select epoch_ms(date_trunc('day', epoch_ms(greatest(a.begin_ms, p.from_ms)))) as day_ms, a.exe,
                       {raw_title} as title, {normalized} as normalized_title,
                       cast(sum(least(a.end_ms, p.to_ms) - greatest(a.begin_ms, p.from_ms)) as bigint) as duration
                from activities a cross join bounds p where {OVERLAP} group by all
            ), classified as (
                select a.day_ms, a.exe, {tags} as tags, a.duration
                from clipped a cross join bounds p {joins}
            )
            select day_ms, exe, tags, cast(sum(duration) as bigint) as duration
            from classified group by day_ms, exe, tags", self.bounds());
        connection.execute(&sql, params_from_iter(self.params(engine)))?;
        Ok(())
    }

    #[cfg(test)]
    pub fn history(
        &self,
        connection: &Connection,
        engine: &ActivityTags,
    ) -> anyhow::Result<RangeUsage> {
        let source = format!(
            "{}, rollup as (
                select epoch_ms(date_trunc('day', epoch_ms(greatest(begin_ms, from_ms)))) as day_ms,
                       exe, duration, tags from tagged
            )",
            self.tagged_rows()
        );
        self.history_from(
            connection,
            source,
            self.params(engine),
            HistoryGrouping::Day,
        )
    }

    pub fn prepared_history(
        &self,
        connection: &Connection,
        grouping: HistoryGrouping,
    ) -> anyhow::Result<RangeUsage> {
        self.history_from(
            connection,
            "with rollup as (select * from prepared_history)".to_owned(),
            Vec::new(),
            grouping,
        )
    }

    fn history_from(
        &self,
        connection: &Connection,
        source: String,
        mut parameters: Vec<Value>,
        grouping: HistoryGrouping,
    ) -> anyhow::Result<RangeUsage> {
        let visible = if self.include_blacklisted {
            "true"
        } else {
            "not list_contains(tags, 'blacklisted')"
        };
        let condition = if let Some(filter) = &self.filter {
            parameters.extend(filter.arguments.iter().cloned().map(Value::Text));
            format!("exe <> 'idle' and {}", filter.predicate)
        } else {
            "true".to_owned()
        };
        let period = match grouping {
            HistoryGrouping::Day => "day_ms",
            HistoryGrouping::Week => "epoch_ms(date_trunc('week', epoch_ms(day_ms)))",
            HistoryGrouping::Month => "epoch_ms(date_trunc('month', epoch_ms(day_ms)))",
        };
        let sql = format!(
            "{}\n{}",
            source,
            include_str!("history_usage.sql")
                .replace("{visible}", visible)
                .replace("{condition}", &condition)
                .replace("{period}", period)
        );
        let mut statement = connection.prepare_cached(&sql)?;
        let mut rows = statement.query(params_from_iter(parameters.iter()))?;
        let mut result = RangeUsage {
            filter_applied: self.filter.is_some(),
            ..Default::default()
        };
        while let Some(row) = rows.next()? {
            if let Some(period_ms) = row.get(0)? {
                let app = row.get_ref(1)?.as_str()?;
                let duration = row.get(2)?;
                if let Some(usage) = result.apps.get_mut(app) {
                    usage.periods.push((period_ms, duration));
                } else {
                    result
                        .apps
                        .entry(app.to_owned())
                        .or_default()
                        .periods
                        .push((period_ms, duration));
                }
            } else {
                let totals = ActivityTotals {
                    active_ms: row.get(2)?,
                    active_days: row.get(3)?,
                };
                if let Some(app) = row.get(1)? {
                    result.apps.entry(app).or_default().totals = totals;
                } else {
                    result.totals = totals;
                    result.has_data = row.get(4)?;
                    result.has_activity = row.get(5)?;
                }
            }
        }
        Ok(result)
    }

    /// Check completeness and read results from the same snapshot. Store missing
    /// assignments between snapshots, using the recorder's connection for durable keys.
    pub fn run<T>(
        &self,
        reader: &mut Connection,
        writer: &std::sync::Mutex<Connection>,
        engine: &ActivityTags,
        read: impl Fn(&Connection) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        for _ in 0..8 {
            let tx = reader.transaction()?;
            let missing = self.missing(&tx, engine)?;
            if missing.is_empty() {
                let result = read(&tx)?;
                tx.commit()?;
                return Ok(result);
            }
            tx.rollback()?;
            let (durable, transient): (Vec<_>, Vec<_>) =
                missing.into_iter().partition(|key| key.kind < RAW_TITLE);
            for batch in durable.chunks(2048) {
                insert_assignments(&mut writer.lock().unwrap(), engine, batch, false)?;
            }
            for batch in transient.chunks(8192) {
                insert_assignments(reader, engine, batch, true)?;
            }
        }
        anyhow::bail!("Activity tags changed while preparing this range. Retry the query.")
    }
}

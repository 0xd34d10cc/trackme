use async_trait::async_trait;
use chrono::{NaiveDate, NaiveDateTime};

use crate::activity::Entry;
use crate::analytics::{DayUsage, RangeUsage, TagFilter};

pub mod duckdb;

#[async_trait]
pub trait Storage: Sync + Send + 'static {
    async fn store(&self, entry: Entry) -> anyhow::Result<()>;
    async fn select(
        &self,
        from: NaiveDateTime,
        to: NaiveDateTime,
        include_blacklisted: bool,
    ) -> anyhow::Result<DayUsage>;
    async fn active_dates(&self) -> anyhow::Result<Vec<NaiveDate>>;
    async fn usage_daily(
        &self,
        from: NaiveDateTime,
        to: NaiveDateTime,
        filter: Option<TagFilter>,
        include_blacklisted: bool,
    ) -> anyhow::Result<RangeUsage>;
    fn tag_revision(&self) -> &str;
}

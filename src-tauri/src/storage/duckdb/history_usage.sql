-- Classify and filter using the original executable paths. Basenames only
-- become the application identity once visibility and tag matching are known.
, matches as materialized (
    select day_ms, exe, duration, {visible} as visible, ({condition}) as matched
    from rollup
), flags as (
    select count(*) filter (where visible and matched) > 0 as has_data,
           count(*) filter (where visible) > 0 as has_activity
    from matches
), active as (
    select day_ms, {period} as period_ms,
           regexp_extract(exe, '[^/\\]*$') as app, duration
    from matches
    where visible and matched and exe <> 'idle' and duration > 0
), totals as (
    select period_ms, app, cast(coalesce(sum(duration), 0) as bigint) as active_ms,
           count(distinct day_ms) as active_days
    from active
    group by grouping sets ((period_ms, app), (app), ())
)
select totals.*, flags.has_data, flags.has_activity
from totals cross join flags
order by period_ms, app

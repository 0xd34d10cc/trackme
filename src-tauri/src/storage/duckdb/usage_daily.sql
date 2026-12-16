-- Appended after the tag joins. The Rust filter parser supplies the two
-- predicates and binds tag names as parameters.
-- Preserve the start-day attribution and clip durations to the overlap window.
, matches as (
    select day_ms, exe, duration, interval_count,
           {visible} as visible, ({condition}) as matched
    from rollup
)
select day_ms,
       exe,
       cast(sum(duration) filter (where visible and matched) as bigint),
       cast(coalesce(sum(interval_count) filter (where visible and matched), 0) as bigint),
       cast(coalesce(sum(interval_count) filter (where visible), 0) as bigint)
from matches
group by grouping sets ((day_ms, exe), ())
having grouping(day_ms) = 1 or count(*) filter (where visible and matched) > 0
order by day_ms, exe

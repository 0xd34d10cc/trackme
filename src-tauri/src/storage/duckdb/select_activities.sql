-- Appended after the tag joins and overlap predicate. Only the clipped
-- duration of hidden activity crosses IPC, in the final summary row.
, classified as (select *, {hidden} as hidden from tagged)
select begin_ms, end_ms, pid, exe, title, 0::bigint as hidden_ms
from classified where not hidden
union all
select null, null, null, null, null, cast(coalesce(sum(duration), 0) as bigint)
from classified where hidden
order by begin_ms nulls last

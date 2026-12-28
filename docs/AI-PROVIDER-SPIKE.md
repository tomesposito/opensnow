# AI provider spike, December 28, 2026

[Issue #59](https://github.com/tomesposito/opensnow/issues/59#issuecomment-8143189570)
paused at the spike. The approved worksheet would exhaust its 100-call
budget on the fixture before it could return five rows.

## What ran

The throwaway probe used DataFusion 54.1.0 and an `EngineService` tenant
with the default 64 MiB greedy pool and two partitions. One volatile async
function sent a chat completion per row to an in-process HTTP server on
loopback. The function requested batches of 16 and allowed eight concurrent
requests per invocation. The server counted actual requests. The probe
measured the full workload without the proposed statement budget.

The Iceberg runs used the regular SQL guard, a temporary SQLite catalog and
128 synthetic support tickets inserted in descending ID order. The first
two query shapes also gave the same counts on an in-memory Arrow batch.

| Iceberg query | Rows returned | Requests |
| --- | ---: | ---: |
| Project the summary with `LIMIT 5` | 5 | 5 |
| State 5 with `ORDER BY id LIMIT 5` | 5 | 128 |
| Select the five tickets in a subquery, then summarize | 5 | 5 |
| `MAX(ai_summarize(body))` | 1 | 128 |

## Why the ordered sample matters

The flat limit reached the Iceberg scan. In the approved state 5 query,
the scan had no limit. The plan ran `AsyncFuncExec` before the top-five
sort, sending every body to the stand-in. A final row count is therefore
insufficient evidence of how many rows left the warehouse.

This candidate for state 5 put the top-five sort before `AsyncFuncExec`
and preserved the requested output order in the measured plan.

```sql
SELECT id, subject, ai_summarize(body) AS summary
FROM (
  SELECT id, subject, body
  FROM support_tickets
  ORDER BY id LIMIT 5
) AS sample
ORDER BY id
```

## Other observations

- A literal made zero requests through physical planning and one during
  execution. A `WHERE` predicate evaluated all 128 rows and made 128 calls.
- Direct calls in `GROUP BY` and `ORDER BY` produced the internal error
  `async functions should not be called directly` with zero requests.
  `MAX` evaluated the function on both sources. The proposed guard must
  explicitly refuse aggregate arguments to prevent those calls.
- The wide batch had 4,096 rows with about 4 KiB of input text each.
  The stand-in deliberately returned 18,000 ASCII characters per request
  to test accounting. The result held 73,744,508 bytes of Arrow arrays.
  Pool reservations were zero at every invocation sample and while the
  result was retained. The 64 MiB pool did not bound this output.

[Tom approved the inner sample on December 28](https://github.com/tomesposito/opensnow/issues/59#issuecomment-8150283250)
with the original budgets and position rules. A final LIMIT alone does
not bound provider calls. The query shape does.

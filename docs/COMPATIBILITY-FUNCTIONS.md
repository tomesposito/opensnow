# SQL Function Compatibility: Snowflake function inventory

This is the function-level companion to docs/COMPATIBILITY.md. That document covers 37 statements. This one covers functions: the Snowflake functions a migrating workload plausibly calls, and what opensnow does with each one today.

Original measurement on December 26, 2026. Issue #60 cases rechecked on December 28, 2026. Issue #62 date and time cases rechecked on December 31, 2026. Engine under test: the shipped workspace at DataFusion 54.1.0 and sqlparser 0.62.0 (docs/PINNED-STACK.md). Snowflake behavior is taken from the official documentation at docs.snowflake.com, category pages and function pages, read the same day.

## How this was measured

Every status below comes from a probe that ran, not from a guess. The probe harness built a session with opensnow_engine::session(), the same SessionContext factory the control plane registers for each tenant (crates/opensnow-engine/src/lib.rs), and ran 399 probe statements against two small tables:

- employees(id, name, dept, salary, hire_date, active): five rows, salaries 100, 80, 90, 70, 60 across departments eng, eng, sales, sales, ops.
- events(id, user_id, payload, amount, created_at): three rows, payload holding JSON text, the same shape spike B3 used.

Each probe pairs one Snowflake call, written the way a Snowflake user writes it, with the result Snowflake documents for that call. The probe result is the value opensnow returned, or the planning error it raised. Where a probe result and the documented Snowflake result disagreed in a way that was not obvious, the Snowflake function page was re-read before the status was assigned. Two early probe expectations of ours were wrong and Snowflake agreed with opensnow (MOD sign rules, below); the probes caught our error, not the engine's.

The probes ran below the SQL guard. That is the right layer for function coverage: the guard (guard_sql in crates/opensnow-control/src/service.rs) parses with the Generic dialect, qualifies table references, and rejects quoted identifiers, comments, and multi-statement input. It does not touch function calls, so a function that runs in the probe runs the same way through the guarded path, and a function the probe rejects is rejected there too.

The [issue #60 and #62 probes](../crates/opensnow-engine/tests/compatibility.rs) run with `cargo test --workspace --test compatibility`. They use the same session factory, including its [function registrations and expression rewrites](../crates/opensnow-engine/src/compat/mod.rs). These function mappings apply to all opensnow query sessions, including PostgreSQL wire clients. The parser and ordinary operators retain their existing rules. The storage writer uses a separate context for mutations.

DATEADD, DATEDIFF and DIV0 now run directly in query sessions. The ARRAY_CONSTRUCT, OBJECT_CONSTRUCT, FLATTEN over arrays and static PIVOT rewrites in [the statement list](COMPATIBILITY.md) remain manual. DIV0 returns zero for a zero divisor. Its old rewrite W05 returned NULL.

## Status key

- RUNS AS WRITTEN: the Snowflake call executes and returns the documented Snowflake result on the probe value.
- RUNS VIA REWRITE: the Snowflake call does not run, but a rewrite documented in docs/COMPATIBILITY.md produces the value, verified in spike B3 and re-verified here. The rewrite is not implemented in code yet.
- SEMANTICS DIFFER: the call executes and returns a value, and the value is not the documented Snowflake result. No error is raised. These are the dangerous rows.
- GAP: the call fails, usually at planning with an invalid function error. Loud, so a migrant notices, but the workload does not run.
- UNVERIFIED: no probe ran for this row. The reason is stated. Nothing in this document guesses a status.

## Counts

The original inventory counts 408 functions across the categories below. Issue #60 moved ten differing functions and one gap (DIV0) to runs as written. Issue #62 moves another 38 gaps to runs as written and extends the tested forms of DATE_PART and TO_TIMESTAMP. Operators are counted separately. A passing probe covers the argument forms shown in the evidence column.

| Status | Rows |
| --- | --- |
| Runs as written | 173 |
| Runs via rewrite | 3 |
| Semantics differ | 0 |
| Gap | 165 |
| Unverified | 67 |

Most gaps are missing names where DataFusion has the same function under a Postgres name (string_agg for LISTAGG, approx_distinct for APPROX_COUNT_DISTINCT, ends_with for ENDSWITH). Those are cheap compat-layer work: a name registry and, for a few, argument reshaping. The semi-structured family still needs a VARIANT type decision. Three date and time functions need time zone decisions.

## Issue #60 results

The eleven function cases now match the tested Snowflake values. The category tables below give the evidence, including the extra RIGHT and numeric TO_CHAR probes. Two operators still differ. Each needs a D-02 decision because the engine sees the same SQL for both dialects.

| Operator | Snowflake | opensnow | Decision for Tom |
| --- | --- | --- | --- |
| `7 / 2` | 3.5 | 3 | Changing integer division globally would change Postgres integer quotients and result types. Keep the core rule or select fractional division by dialect? Use `7::DOUBLE / 2` for 3.5 today. |
| `(ARRAY[10, 20, 30])[0]` and `[1]` | 10 and 20 | NULL and 10 | Changing subscripts globally would shift every one-based Postgres lookup. Keep one-based brackets or select the base by dialect? Use `[1]` and `[2]` for 10 and 20 today. |

Two near misses were checked and cleared. MOD: Snowflake MOD uses truncation-based division, so MOD(-10, 3) is -1, and the opensnow % operator also gives -1 (probe SUP01). The MOD function name is a gap, its semantics through % are not. The || operator returns NULL when an argument is NULL, matching Snowflake (probe STR76); only the CONCAT function form differs.

## Numeric functions

Source: Snowflake numeric functions category page. 36 rows: 30 run, 6 gaps.

| Function | Status | Evidence |
| --- | --- | --- |
| ABS | Runs as written | ABS(-5) = 5 |
| CEIL | Runs as written | CEIL(3.14) = 4, CEIL(-3.14) = -3 |
| FLOOR | Runs as written | FLOOR(3.99) = 3 |
| ROUND | Runs as written | ROUND(2.5) = 3, ROUND(-2.5) = -3, ROUND(3.145, 2) = 3.15, ROUND(125.0, -2) = 100 |
| TRUNC | Runs as written | TRUNC(3.99) = 3 |
| TRUNCATE | Gap | Invalid function 'truncate'; the TRUNC spelling runs |
| DIV0 | Runs as written | `DIV0(10, 0)` = 0, `DIV0(7, 2)` = 3.5 and `DIV0(1, NULL)` = NULL. Uses double precision. See [SF14](COMPATIBILITY.md#sf14--div0) for the W05 correction. |
| DIV0NULL | Gap | Invalid function 'div0null' |
| MOD | Gap | Invalid function 'mod'; the % operator matches Snowflake MOD semantics (truncation-based) |
| SIGN | Gap | Invalid function 'sign' |
| SQUARE | Gap | Invalid function 'square' |
| WIDTH_BUCKET | Gap | Invalid function 'width_bucket' |
| CBRT | Runs as written | CBRT(27) = 3 |
| EXP | Runs as written | EXP(1) = 2.718281828459045 |
| FACTORIAL | Runs as written | FACTORIAL(5) = 120 |
| POW, POWER | Runs as written | Both spellings = 1024 for (2, 10) |
| SQRT | Runs as written | SQRT(144) = 12 |
| LN | Runs as written | LN(10) = 2.302585092994046 |
| LOG | Runs as written | LOG(2, 8) = 3 (base first, as in Snowflake) |
| ACOS, ACOSH, ASIN, ASINH, ATAN, ATAN2, ATANH, COS, COSH, COT, DEGREES, PI, RADIANS, SIN, SINH, TAN, TANH | Runs as written | Probed at standard points (0, 1, pi); all values match the documented results |

Operator note: / on two integers is integer division in opensnow and decimal division in Snowflake (see issue #60 results). % matches Snowflake MOD.

## String and binary functions

Source: Snowflake string and binary functions category page, minus its AI section (excluded below). 84 rows: 32 run, 40 gaps, 12 unverified.

| Function | Status | Evidence |
| --- | --- | --- |
| ASCII | Runs as written | ASCII('A') = 65 |
| BIT_LENGTH | Runs as written | BIT_LENGTH('abc') = 24 |
| CHR | Runs as written | CHR(65) = 'A' |
| CHAR | Gap | Invalid function 'char'; CHR runs |
| CONCAT | Runs as written | `CONCAT('a', NULL)` and `CONCAT('x', NULL, 'z')` both return NULL. |
| CONCAT_WS | Runs as written | CONCAT_WS('-', 'a', 'b') = 'a-b' |
| INSERT | Gap | Invalid function 'insert' (string overlay function) |
| LENGTH | Runs as written | LENGTH('hello') = 5 |
| LEN | Gap | Invalid function 'len' |
| LPAD | Runs as written | LPAD('abc', 6, '*') = '***abc'; LPAD('abc', 2) = 'ab' |
| LTRIM | Runs as written | Space and character forms both match |
| OCTET_LENGTH | Runs as written | OCTET_LENGTH('abc') = 3 |
| PARSE_IP | Gap | Invalid function 'parse_ip' |
| PARSE_URL | Gap | Invalid function 'parse_url' |
| REPEAT | Runs as written | REPEAT('ab', 3) = 'ababab' |
| REVERSE | Runs as written | REVERSE('abc') = 'cba' |
| RPAD | Runs as written | RPAD('abc', 6, '*') = 'abc***' |
| RTRIM | Runs as written | Space and character forms both match |
| RTRIMMED_LENGTH | Gap | Invalid function 'rtrimmed_length' |
| SOUNDEX | Gap | Invalid function 'soundex' |
| SOUNDEX_P123 | Gap | Invalid function 'soundex_p123' |
| SPACE | Gap | Invalid function 'space' |
| SPLIT | Gap | Invalid function 'split'; DataFusion string_to_array exists under another name and returns a list, not a VARIANT array |
| SPLIT_PART | Runs as written | Index 2 gives 'b'; index -1 gives 'c', both as Snowflake documents |
| SPLIT_TO_TABLE | Gap | Table function form not implemented |
| STRTOK | Gap | Invalid function 'strtok' |
| STRTOK_TO_ARRAY | Gap | Invalid function 'strtok_to_array' |
| STRTOK_SPLIT_TO_TABLE | Gap | Table function form not implemented |
| TRANSLATE | Runs as written | TRANSLATE('abc', 'b', 'X') = 'aXc'; deletion form TRANSLATE('abc', 'b', '') = 'ac' |
| TRIM | Runs as written | Space and character forms both match |
| UNICODE | Gap | Invalid function 'unicode' |
| UUID_STRING | Gap | Invalid function 'uuid_string'; DataFusion uuid() exists under another name |
| INITCAP | Runs as written | INITCAP('hello world') = 'Hello World' |
| LOWER | Runs as written | LOWER('AbC') = 'abc' |
| UPPER | Runs as written | UPPER('aBc') = 'ABC' |
| REGEXP, RLIKE (operators) | Gap | The planner rejects the RLike AST node: 'abc' RLIKE 'b' does not run |
| REGEXP_COUNT | Runs as written | REGEXP_COUNT('abcabc', 'abc') = 2 |
| REGEXP_EXTRACT_ALL | Gap | Invalid function 'regexp_extract_all' |
| REGEXP_INSTR | Runs as written | REGEXP_INSTR('abcabc', 'bc') = 2 |
| REGEXP_LIKE | Runs as written | REGEXP_LIKE('abc', 'b') = true |
| REGEXP_REPLACE | Runs as written | `REGEXP_REPLACE('abc123', '[0-9]', '#')` = `abc###`. Three arguments replace every match. A fourth argument still supplies explicit flags. |
| REGEXP_SUBSTR | Gap | Invalid function 'regexp_substr' |
| REGEXP_SUBSTR_ALL | Gap | Invalid function 'regexp_substr_all' |
| CHARINDEX | Gap | Invalid function 'charindex'; POSITION runs |
| CONTAINS | Runs as written | CONTAINS('abc', 'b') = true |
| EDITDISTANCE | Gap | Invalid function 'editdistance'; DataFusion levenshtein exists under another name |
| ENDSWITH | Gap | Invalid function 'endswith'; DataFusion ends_with runs (verified) |
| STARTSWITH | Gap | Invalid function 'startswith'; DataFusion starts_with runs (verified) |
| ILIKE | Runs as written | Statement SF09 in docs/COMPATIBILITY.md |
| LIKE | Runs as written | Standard operator |
| LIKE ANY | Gap | Planner: ANY in LIKE expression is not implemented |
| ILIKE ANY | Gap | Planner: ANY in LIKE expression is not implemented |
| LIKE ALL | Unverified | Not probed; the ANY forms fail in the planner, the ALL form was not run separately |
| JAROWINKLER_SIMILARITY | Gap | Invalid function 'jarowinkler_similarity' |
| LEFT | Runs as written | `LEFT('abc', -1)` returns an empty string. `LEFT('éab', 1)` = `é`. |
| POSITION | Runs as written | POSITION('bc' IN 'abcabc') = 2 |
| REPLACE | Runs as written | REPLACE('aaa', 'a', 'b') = 'bbb' |
| RIGHT | Runs as written | `RIGHT('abc', -1)` returns an empty string. `RIGHT('éab', 2)` = `ab`. |
| SUBSTR, SUBSTRING | Runs as written | `SUBSTRING('abcdef', -2)` and `SUBSTR('abcdef', -2)` both return `ef`. Negative starts count characters from the end. |
| COMPRESS | Gap | Invalid function 'compress' |
| DECOMPRESS_BINARY, DECOMPRESS_STRING | Unverified | Not probed; the family representative COMPRESS is absent |
| BASE64_ENCODE | Gap | Invalid function 'base64_encode' |
| BASE64_DECODE_STRING | Gap | Invalid function 'base64_decode_string' |
| BASE64_DECODE_BINARY | Unverified | Not probed; the string form is absent |
| HEX_ENCODE | Gap | Invalid function 'hex_encode' |
| HEX_DECODE_STRING | Gap | Invalid function 'hex_decode_string' |
| HEX_DECODE_BINARY | Unverified | Not probed; the string form is absent |
| TRY_BASE64_DECODE_STRING | Gap | Invalid function 'try_base64_decode_string' |
| TRY_BASE64_DECODE_BINARY | Unverified | Not probed |
| TRY_HEX_DECODE_STRING | Gap | Invalid function 'try_hex_decode_string' |
| TRY_HEX_DECODE_BINARY | Unverified | Not probed |
| MD5 | Runs as written | MD5('abc') = 900150983cd24fb0d6963f7d28e17f72 |
| MD5_HEX | Gap | Invalid function 'md5_hex'; MD5 runs |
| MD5_BINARY | Gap | Invalid function 'md5_binary' |
| MD5_NUMBER_LOWER64, MD5_NUMBER_UPPER64 | Unverified | Not probed |
| SHA1, SHA1_HEX | Gap | Invalid function 'sha1' |
| SHA1_BINARY | Unverified | Not probed |
| SHA2, SHA2_HEX | Gap | Invalid function 'sha2'; DataFusion sha256 exists under another name and argument shape |
| SHA2_BINARY | Unverified | Not probed |
| HASH | Gap | Invalid function 'hash' |
| HASH_AGG | Gap | Counted with the aggregate functions |
| COLLATE | Gap | Invalid function 'collate'; collations are not a concept in the engine today |
| COLLATION | Unverified | Not probed |

## Date and time functions

The [Snowflake date and time inventory](https://docs.snowflake.com/en/sql-reference/functions-date-time) has 47 entries. On the tested calls, 44 run as written and 3 remain gaps. The [session probes](../crates/opensnow-engine/tests/compatibility.rs) cover each name separately or alongside related calls.

| Function | Status | Evidence |
| --- | --- | --- |
| DATE_FROM_PARTS | Runs as written | `DATE_FROM_PARTS(2024, 2, 29)` returns DATE 2024-02-29. See the range restriction below. |
| TIME_FROM_PARTS | Runs as written | `TIME_FROM_PARTS(10, 30, 45)` gives 10:30:45. The optional fourth part is nanoseconds. |
| TIMESTAMP_FROM_PARTS | Runs as written | Six numeric parts give 2024-03-15 10:30:45. A DATE and TIME pair preserves 123 nanoseconds. |
| DATE_PART | Runs as written | `'epoch_second'` and `'epoch_seconds'` give the same value as `'epoch'`. Existing month, dow, doy, quarter and week parts still work. |
| EXTRACT | Runs as written | PG13 in [the statement list](COMPATIBILITY.md). EPOCH and YEAR checked alongside DATE_PART. |
| DAYNAME, MONTHNAME | Runs as written | 2024-03-15 gives Fri and Mar. |
| HOUR, MINUTE, SECOND | Runs as written | 23:45:56.987 gives 23, 45 and 56. |
| LAST_DAY | Runs as written | February 2024 ends on the 29th. Week, quarter and year ends for 2024-03-15 are March 17, March 31 and December 31. |
| NEXT_DAY, PREVIOUS_DAY | Runs as written | From Friday 2024-03-15 the next Friday is March 22 and the previous Friday is March 8. Two letters suffice. |
| YEAR, MONTH, DAY, DAYOFMONTH | Runs as written | 2024-03-15 gives 2024, 3, 15 and 15. |
| DAYOFWEEK, DAYOFWEEKISO | Runs as written | Sunday 2024-03-17 gives 0 and 7. |
| DAYOFYEAR, QUARTER | Runs as written | March 1 in 2024 is day 61. April 1 is in quarter 2. |
| WEEK, YEAROFWEEK | Runs as written | 2021-01-01 is in week 53 of 2020 under the default week settings. |
| WEEKISO, YEAROFWEEKISO | Runs as written | 2018-12-31 is in ISO week 1 of 2019. |
| ADD_MONTHS | Runs as written | January 31 plus one month gives February 29 in 2024. February 29 plus one month gives March 31. January 30 minus one month gives December 30. |
| DATEADD | Runs as written | `DATEADD(day, 7, DATE '2024-02-23')` gives March 1. `DATEADD('MONTH', -1, '2024-03-31')` gives February 29. Adding hours to a DATE returns a timestamp. |
| DATEDIFF | Runs as written | `DATEDIFF(month, '2024-01-31', '2024-02-01')` gives 1. Probes cross year, quarter, month, week, day, hour, minute and second boundaries in a millisecond. |
| TIMEADD, TIMESTAMPADD | Runs as written | One minute before 00:00:30 gives 23:59:30. One hour after January 31 at 23:59 gives February 1 at 00:59. |
| TIMEDIFF, TIMESTAMPDIFF | Runs as written | 00:00:01.1 to 00:00:00.9 crosses -1 second boundary. 10:59:59 to 11:00:00 crosses 1 hour boundary. |
| MONTHS_BETWEEN | Runs as written | March 31 minus February 29 gives 1. The fractional part uses the day and time difference over 31 days, except for matching days of month or two month ends. |
| DATE_TRUNC | Runs as written | `DATE_TRUNC('month', DATE '2024-03-15')` returns DATE 2024-03-01. An hour truncation of a TIMESTAMP keeps its timestamp type. |
| TIME_SLICE | Runs as written | The width must be a positive integer. A 15-minute slice at 12:37:03 starts at 12:30. The four-month slice containing 2019-02-28 ends at 2019-05-01. Also checked pre-1970 and two-week slices. |
| CONVERT_TIMEZONE | Gap | Both the two- and three-argument calls fail at planning. |
| TO_DATE | Runs as written | Parses `'2024-03-15'` as a date. |
| DATE (function form) | Runs as written | `DATE('2024-03-15')` gives 2024-03-15. |
| TO_TIME | Runs as written | Parses `'10:30:00'` as a time. |
| TIME (function form) | Runs as written | `TIME('10:30:00')` gives 10:30:00. |
| TO_TIMESTAMP | Runs as written | `TO_TIMESTAMP('15/03/2024', 'DD/MM/YYYY')` gives midnight on March 15. A time model, a native `%d/%m/%Y` format and numeric seconds also work. |
| TO_TIMESTAMP_NTZ | Runs as written | A plain timestamp, a formatted date and a DATE value all give timestamps without a time zone. A DATE starts at midnight. |
| TO_TIMESTAMP_LTZ, TO_TIMESTAMP_TZ | Gap | Both names fail at planning. |
| TRY_TO_DATE | Runs as written | 2024-02-29 parses. 2023-02-29, bad text and NULL give NULL. |
| TRY_TO_TIME | Runs as written | 10:30:00 parses. Bad text and NULL give NULL. |
| TRY_TO_TIMESTAMP | Runs as written | Plain timestamps and `DD/MM/YYYY` parse. Bad text, unsupported models and NULL give NULL. Valid rows survive a bad row in the same batch. |

[Week rules](https://docs.snowflake.com/en/sql-reference/functions-date-time#calendar-weeks-and-weekdays) use Snowflake's defaults of 0 for both WEEK_START and WEEK_OF_YEAR_POLICY. Weeks start on Monday and week 1 contains January 4. Only these defaults are supported. [TIME_SLICE](https://docs.snowflake.com/en/sql-reference/functions/time_slice) aligns slices to January 1, 1970, or the preceding Monday for weeks. END is the start of the next slice.

Constructors require valid parts. Month 13, day 32 and impossible dates raise errors here, even though [Snowflake accepts out-of-range parts](https://docs.snowflake.com/en/sql-reference/functions/date_from_parts). Date and time input models share [TO_CHAR's supported tokens](#to_char-formats). Timestamp results use nanosecond precision and must fit the engine's timestamp range. For date arithmetic on a text column, use `TO_DATE` first if the result should stay a date. A text column can also hold times, so the result otherwise uses a timestamp.

Tom needs to decide how to represent local and offset timestamps, which time zone applies to a session and which time zone database supplies named zones and daylight saving rules. Until then CONVERT_TIMEZONE, TO_TIMESTAMP_LTZ and TO_TIMESTAMP_TZ remain unavailable.

The alert scheduling functions on the category page (LAST_SUCCESSFUL_SCHEDULED_TIME, SCHEDULED_TIME) are excluded below: they describe Snowflake's own alert scheduler.

## Aggregate functions

Source: Snowflake aggregate functions category page. 73 rows: 18 run, 27 gaps, 28 unverified. Window forms are covered in the next section.

| Function | Status | Evidence |
| --- | --- | --- |
| ANY_VALUE | Gap | Invalid function 'any_value' |
| AVG | Runs as written | AVG(salary) = 80 |
| CORR | Runs as written | CORR(salary, salary) = 1 within float error |
| COUNT | Runs as written | COUNT(*) = 5 |
| COUNT_IF | Gap | Invalid function 'count_if'; the COUNT(*) FILTER (WHERE ...) form runs (statement PG11) |
| COVAR_POP | Runs as written | COVAR_POP(salary, salary) = 200 |
| COVAR_SAMP | Runs as written | COVAR_SAMP(salary, salary) = 250 |
| LISTAGG | Gap | Invalid function 'listagg', including the WITHIN GROUP form; DataFusion string_agg runs and produced 'Alice, Bob, Carol, Dave, Erin' for the same data, but it is a different name and syntax (no WITHIN GROUP) |
| MAX | Runs as written | 100 |
| MAX_BY | Gap | Invalid function 'max_by' |
| MEDIAN | Runs as written | MEDIAN(salary) = 80 |
| MIN | Runs as written | 60 |
| MIN_BY | Gap | Invalid function 'min_by' |
| MODE | Gap | Invalid function 'mode' |
| PERCENTILE_CONT | Runs as written | PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY salary) = 80; the WITHIN GROUP syntax runs |
| PERCENTILE_DISC | Gap | Invalid function 'percentile_disc', including the WITHIN GROUP form |
| STDDEV, STDDEV_SAMP | Runs as written | 15.811388300841896 (sample) |
| STDDEV_POP | Runs as written | 14.142135623730951 |
| SUM | Runs as written | 400 |
| VAR_POP | Runs as written | 200 |
| VAR_SAMP | Runs as written | 250 |
| VARIANCE, VARIANCE_SAMP | Gap | The VARIANCE spelling is invalid; VAR_SAMP runs |
| VARIANCE_POP | Gap | The VARIANCE_POP spelling is invalid; VAR_POP runs |
| BITAND_AGG | Gap | Invalid function 'bitand_agg'; DataFusion bit_and exists under another name |
| BITOR_AGG | Gap | Invalid function 'bitor_agg'; DataFusion bit_or exists |
| BITXOR_AGG | Gap | Invalid function 'bitxor_agg'; DataFusion bit_xor exists |
| BOOLAND_AGG | Gap | Invalid function 'booland_agg'; DataFusion bool_and exists |
| BOOLOR_AGG | Gap | Invalid function 'boolor_agg'; DataFusion bool_or exists |
| BOOLXOR_AGG | Gap | Invalid function 'boolxor_agg' |
| HASH_AGG | Gap | Invalid function 'hash_agg' |
| ARRAY_AGG | Runs as written | ARRAY_AGG(DISTINCT dept) returned the three departments as a list |
| ARRAY_SUM | Gap | Invalid function 'array_sum' |
| OBJECT_AGG | Gap | Invalid function 'object_agg' |
| REGR_COUNT | Runs as written | REGR_COUNT(salary, id) = 5 |
| REGR_SLOPE | Runs as written | REGR_SLOPE(salary, salary) = 1 |
| REGR_AVGX, REGR_AVGY, REGR_INTERCEPT, REGR_R2, REGR_SXX, REGR_SXY, REGR_SYY | Unverified | Not probed individually; two family members (REGR_COUNT, REGR_SLOPE) run |
| KURTOSIS | Gap | Invalid function 'kurtosis' |
| SKEW | Gap | Invalid function 'skew' |
| ARRAY_UNION_AGG, ARRAY_UNIQUE_AGG | Unverified | Not probed |
| BITMAP_CONSTRUCT_AGG | Gap | Invalid function 'bitmap_construct_agg' (family representative) |
| BITMAP_AND, BITMAP_AND_AGG, BITMAP_BIT_POSITION, BITMAP_BUCKET_NUMBER, BITMAP_COUNT, BITMAP_OR, BITMAP_OR_AGG, BITMAP_TO_ARRAY, BITMAP_ABSOLUTE_POSITION, BITMAP_BIT_POSITION | Unverified | Not probed individually; the family representative is absent and the bitmap state format is Snowflake-specific |
| APPROX_COUNT_DISTINCT | Gap | Invalid function 'approx_count_distinct'; DataFusion approx_distinct runs and returned 3 (verified) |
| HLL | Gap | Invalid function 'hll' |
| HLL_ACCUMULATE, HLL_COMBINE, HLL_ESTIMATE, HLL_EXPORT, HLL_IMPORT | Unverified | Not probed; the head function HLL is absent |
| DATASKETCHES_HLL | Gap | Invalid function 'datasketches_hll' (family representative) |
| DATASKETCHES_HLL_ACCUMULATE, DATASKETCHES_HLL_COMBINE, DATASKETCHES_HLL_ESTIMATE | Unverified | Not probed |
| APPROXIMATE_JACCARD_INDEX, APPROXIMATE_SIMILARITY, MINHASH, MINHASH_COMBINE | Unverified | Not probed; MinHash state is Snowflake-specific |
| APPROX_TOP_K | Gap | Invalid function 'approx_top_k' |
| APPROX_TOP_K_ACCUMULATE, APPROX_TOP_K_COMBINE, APPROX_TOP_K_ESTIMATE | Unverified | Not probed |
| APPROX_PERCENTILE | Gap | Invalid function 'approx_percentile'; DataFusion approx_percentile_cont exists under another name |
| APPROX_PERCENTILE_ACCUMULATE, APPROX_PERCENTILE_COMBINE, APPROX_PERCENTILE_ESTIMATE | Unverified | Not probed |
| GROUPING | Runs as written | GROUPING(dept) over GROUP BY ROLLUP(dept) returned 0 for detail rows and 1 for the total row |
| GROUPING_ID | Gap | Invalid function 'grouping_id'; GROUPING runs |

Excluded from this section: ACCUMULATE and AGG (semantic view machinery), the AI aggregates, and the VECTOR_ aggregates. See exclusions.

## Window functions

Source: Snowflake window functions category page. 17 rows: 13 run, 4 gaps. Aggregate functions used as window functions take their status from the aggregate section; two were spot-checked in window form (SUM OVER and MEDIAN OVER, both run).

| Function | Status | Evidence |
| --- | --- | --- |
| ROW_NUMBER | Runs as written | Statement ST03 |
| RANK | Runs as written | Probed over salary |
| DENSE_RANK | Runs as written | Probed over salary |
| NTILE | Runs as written | NTILE(2) probed |
| LAG | Runs as written | First row gives NULL |
| LEAD | Runs as written | Probed over salary |
| FIRST_VALUE | Runs as written | Probed over salary |
| LAST_VALUE | Runs as written | Probed with an explicit full frame |
| NTH_VALUE | Runs as written | NTH_VALUE(name, 2) probed |
| CUME_DIST | Runs as written | First row 0.2 over five rows |
| PERCENT_RANK | Runs as written | First row 0 |
| RATIO_TO_REPORT | Gap | Invalid function 'ratio_to_report' |
| CONDITIONAL_CHANGE_EVENT | Gap | Invalid function 'conditional_change_event' |
| CONDITIONAL_TRUE_EVENT | Gap | Invalid function 'conditional_true_event' |
| INTERPOLATE_BFILL, INTERPOLATE_FFILL, INTERPOLATE_LINEAR | Gap | INTERPOLATE_LINEAR probed: invalid function; the family is one row |
| SUM (window form) | Runs as written | Statement ST04 |
| MEDIAN (window form) | Runs as written | MEDIAN(salary) OVER () = 80 |

## Semi-structured and structured data functions

Source: Snowflake semi-structured and structured data functions category page. 59 rows: 17 run, 3 via rewrite, 31 gaps, 8 unverified.

The shape of this section is the VARIANT type. opensnow has no VARIANT, OBJECT, or semi-structured ARRAY type today: JSON lands as text (the events.payload column in the probes is a string), and the engine's arrays and structs are typed Arrow values. The ARRAY_ functions that run do so on typed lists, and their results match Snowflake on the probe values. Bracket subscripts remain one-based. Everything that starts from PARSE_JSON has nowhere to land.

| Function | Status | Evidence |
| --- | --- | --- |
| PARSE_JSON | Gap | Invalid function 'parse_json' |
| CHECK_JSON | Gap | Invalid function 'check_json' |
| CHECK_XML | Gap | Invalid function 'check_xml' |
| PARSE_XML | Unverified | Not probed; PARSE_JSON, the family representative, is absent |
| JSON_EXTRACT_PATH_TEXT | Gap | Invalid function 'json_extract_path_text' |
| STRIP_NULL_VALUE | Gap | Invalid function 'strip_null_value' |
| GET | Gap | Invalid function 'get' |
| GET_PATH, colon path (:) | Gap | GET_PATH is an invalid function; the colon form fails in the physical planner ('Colon' operator not supported), the same gap as statement SF03 |
| GET_IGNORE_CASE | Unverified | Not probed |
| OBJECT_KEYS | Gap | Invalid function 'object_keys' |
| XMLGET | Gap | Invalid function 'xmlget' |
| FLATTEN | Runs via rewrite | Arrays only: the documented rewrite to unnest runs (W06, re-verified). FLATTEN over JSON or VARIANT input is a gap; there is no value to flatten until PARSE_JSON exists |
| ARRAY_CONSTRUCT | Runs via rewrite | Documented rewrite to make_array runs (W04, re-verified); the name itself is invalid. Caveat from docs/COMPATIBILITY.md: the result is a typed list |
| ARRAY_CONSTRUCT_COMPACT | Gap | Invalid function 'array_construct_compact'; DataFusion array_compact exists |
| ARRAY_CONSTRUCT_STRUCTURED | Unverified | Not probed; structured types are out of scope below |
| OBJECT_CONSTRUCT | Runs via rewrite | Documented rewrite to named_struct runs (W03, re-verified); the name itself is invalid. Caveat: the result is a struct, not JSON |
| OBJECT_CONSTRUCT_KEEP_NULL | Gap | Invalid function 'object_construct_keep_null' |
| OBJECT_CONSTRUCT_KEEP_NULL_STRUCTURED | Unverified | Not probed |
| OBJECT_DELETE | Gap | Invalid function 'object_delete' |
| OBJECT_INSERT | Gap | Invalid function 'object_insert' |
| OBJECT_PICK | Gap | Invalid function 'object_pick' |
| ARRAY_APPEND | Runs as written | ARRAY_APPEND(ARRAY[1, 2], 3) = [1, 2, 3] |
| ARRAY_CAT | Runs as written | ARRAY_CAT(ARRAY[1, 2], ARRAY[3]) = [1, 2, 3] |
| ARRAY_COMPACT | Runs as written | ARRAY_COMPACT(ARRAY[1, NULL, 2]) = [1, 2] |
| ARRAY_CONTAINS | Runs as written | ARRAY_CONTAINS(ARRAY[1, 2, 3], 2) = true |
| ARRAY_DISTINCT | Runs as written | ARRAY_DISTINCT(ARRAY[1, 1, 2]) = [1, 2] |
| ARRAY_EXCEPT | Runs as written | ARRAY_EXCEPT(ARRAY[1, 2, 3], ARRAY[2]) = [1, 3] |
| ARRAY_FLATTEN | Gap | Invalid function 'array_flatten'; DataFusion flatten exists under the shorter name |
| ARRAY_GENERATE_RANGE | Gap | Invalid function 'array_generate_range' |
| ARRAY_INSERT | Gap | Invalid function 'array_insert' |
| ARRAY_INTERSECTION | Gap | Invalid function 'array_intersection'; DataFusion array_intersect exists under another name |
| ARRAY_MAX | Runs as written | ARRAY_MAX(ARRAY[1, 5, 3]) = 5 |
| ARRAY_MIN | Runs as written | ARRAY_MIN(ARRAY[1, 5, 3]) = 1 |
| ARRAY_POSITION | Runs as written | `ARRAY_POSITION(ARRAY[10, 20, 30], 20)` = 1. Also accepts [Snowflake’s value-first order](https://docs.snowflake.com/en/sql-reference/functions/array_position). Two arguments give a zero-based position or NULL for no match. The three-argument overload stays one-based. |
| ARRAY_PREPEND | Gap | The name is registered but the probe forms fail at planning for both Int64 and Float64 lists ('array_prepend does not support type ...'), so no Snowflake-shaped call ran |
| ARRAY_REMOVE | Runs as written | `ARRAY_REMOVE(ARRAY[1, 2, 2, 3], 2)` = `[1, 3]`. Removes every match. |
| ARRAY_REMOVE_AT | Gap | Invalid function 'array_remove_at' |
| ARRAY_REPEAT | Runs as written | ARRAY_REPEAT(1, 3) = [1, 1, 1] |
| ARRAY_REVERSE | Runs as written | ARRAY_REVERSE(ARRAY[1, 2, 3]) = [3, 2, 1] |
| ARRAY_SIZE | Gap | Invalid function 'array_size'; DataFusion array_length and cardinality exist |
| ARRAY_SLICE | Runs as written | `ARRAY_SLICE(ARRAY[1, 2, 3, 4], 1, 3)` = `[2, 3]`. Zero-based start and exclusive end. Negative bounds count from the end. Bracket slices and the stride overload are unchanged. |
| ARRAY_SORT | Runs as written | ARRAY_SORT(ARRAY[3, 1, 2]) = [1, 2, 3] |
| ARRAY_TO_STRING | Runs as written | ARRAY_TO_STRING(ARRAY[1, 2, 3], '-') = '1-2-3' |
| ARRAYS_OVERLAP | Runs as written | ARRAYS_OVERLAP(ARRAY[1, 2], ARRAY[2, 3]) = true |
| ARRAYS_TO_OBJECT | Gap | Invalid function 'arrays_to_object' |
| ARRAYS_ZIP | Runs as written | Returned pairs as structs; the element type is a struct, not a VARIANT OBJECT |
| FILTER (higher-order) | Gap | Invalid function 'filter' in the Snowflake lambda form |
| REDUCE (higher-order) | Unverified | Not probed; FILTER and TRANSFORM, the family representatives, are absent |
| TRANSFORM (higher-order) | Gap | Invalid function 'transform' |
| MAP_CONSTRUCT | Gap | Invalid function 'map_construct' (family representative) |
| MAP_CAT, MAP_CONTAINS_KEY, MAP_DELETE, MAP_ENTRIES, MAP_INSERT, MAP_KEYS, MAP_PICK, MAP_SIZE | Unverified | Not probed individually; the family representative is absent and opensnow exposes no MAP type in Snowflake's shape |
| TO_ARRAY | Gap | Invalid function 'to_array' |
| TO_JSON | Gap | Invalid function 'to_json' |
| TO_OBJECT | Gap | Invalid function 'to_object' |
| TO_VARIANT | Gap | Invalid function 'to_variant'; there is no VARIANT type to convert to |
| TO_XML | Gap | Invalid function 'to_xml' |
| AS_ family (AS_ARRAY, AS_VARCHAR, AS_DATE, AS_DECIMAL, AS_DOUBLE, AS_INTEGER, AS_OBJECT, and the rest) | Unverified | Not probed individually; the probed chain AS_INTEGER(TO_VARIANT(1)) fails at TO_VARIANT, because the family casts from VARIANT and opensnow has no VARIANT value to cast |
| IS_ family (IS_ARRAY, IS_OBJECT, IS_INTEGER, and the rest) | Unverified | Not probed individually; the family tests VARIANT values, which opensnow cannot hold today |
| TYPEOF | Gap | Invalid function 'typeof' |

## Conditional expression functions

Source: Snowflake conditional expression functions page. 26 rows: 12 run, 11 gaps, 3 unverified.

| Function | Status | Evidence |
| --- | --- | --- |
| BETWEEN | Runs as written | 5 BETWEEN 1 AND 10 = true |
| CASE | Runs as written | Statement ST05 |
| COALESCE | Runs as written | COALESCE(NULL, NULL, 3) = 3 |
| IN | Runs as written | Standard operator |
| IS NULL, IS NOT NULL | Runs as written | Standard operator |
| IS DISTINCT FROM | Runs as written | 1 IS DISTINCT FROM NULL = true |
| NULLIF | Runs as written | NULLIF(1, 1) = NULL |
| GREATEST | Runs as written | GREATEST(1, 5, 3) = 5 |
| LEAST | Runs as written | LEAST(1, 5, 3) = 1 |
| IFNULL | Runs as written | IFNULL(NULL, 'x') = 'x' |
| NVL | Runs as written | NVL(NULL, 'x') = 'x' |
| NVL2 | Runs as written | NVL2(NULL, 'a', 'b') = 'b'; NVL2(1, 'a', 'b') = 'a' |
| BOOLAND | Gap | Invalid function 'booland' |
| BOOLNOT | Gap | Invalid function 'boolnot' |
| BOOLOR | Gap | Invalid function 'boolor' |
| BOOLXOR | Gap | Invalid function 'boolxor' |
| DECODE | Gap | The name exists but means bytes decoding in DataFusion (2 arguments); the Snowflake 4-argument form fails at planning. A name collision, not a partial match |
| EQUAL_NULL | Gap | Invalid function 'equal_null' |
| GREATEST_IGNORE_NULLS | Gap | Invalid function 'greatest_ignore_nulls' |
| IFF | Gap | Invalid function 'iff' |
| LEAST_IGNORE_NULLS | Gap | Invalid function 'least_ignore_nulls' |
| NULLIFZERO | Gap | Invalid function 'nullifzero' |
| ZEROIFNULL | Gap | Invalid function 'zeroifnull' |
| IS_NULL_VALUE | Unverified | Not probed; it tests VARIANT values (see the semi-structured section) |
| REGR_VALX, REGR_VALY | Unverified | Not probed; both are only meaningful inside regression aggregates |

## Conversion functions

Source: Snowflake conversion functions category page. 18 rows counted here: 3 run, 12 gaps, 3 unverified. TO_DATE, TO_TIME, TO_TIMESTAMP and their TRY_ forms are counted in the date and time section; TO_ARRAY, TO_OBJECT, and TO_VARIANT are counted in the semi-structured section.

| Function | Status | Evidence |
| --- | --- | --- |
| CAST, :: | Runs as written | Statements PG02 and CNV probes |
| TRY_CAST | Runs as written | Statement SF13, re-verified on DataFusion 54.1.0 |
| TO_CHAR | Runs as written | `TO_CHAR(DATE '2024-04-05', 'Mon DD, YYYY')` = `Apr 05, 2024`. `TO_CHAR(1234.5, 'FM9,999.00')` = `1,234.50`. See the supported models below. |
| TO_VARCHAR | Gap | Invalid function 'to_varchar'; TO_CHAR exists but see the row above |
| TO_BINARY | Gap | Invalid function 'to_binary' |
| TRY_TO_BINARY | Gap | Invalid function 'try_to_binary' |
| TO_DECIMAL, TO_NUMBER, TO_NUMERIC | Gap | All three names invalid |
| TO_DOUBLE | Gap | Invalid function 'to_double' |
| TO_BOOLEAN | Gap | Invalid function 'to_boolean' |
| TRY_TO_DECIMAL | Gap | Invalid function 'try_to_decimal' |
| TRY_TO_DOUBLE | Gap | Invalid function 'try_to_double' |
| TRY_TO_BOOLEAN | Gap | Invalid function 'try_to_boolean' |
| TO_DECFLOAT | Gap | Invalid function 'to_decfloat'; opensnow has no DECFLOAT type |
| TRY_TO_DECFLOAT | Unverified | Not probed |
| TRY_TO_NUMBER, TRY_TO_NUMERIC | Unverified | Not probed; the TRY_TO_DECIMAL spelling is absent |

### TO_CHAR formats

The two-argument form supports a subset of [Snowflake format models](https://docs.snowflake.com/en/sql-reference/sql-format-models). Date and time tokens include `YYYY`, `YY`, `MMMM`, `MON`, `MM`, `DD`, `DY`, `HH24`, `HH12`, `HH`, `MI`, `SS`, `AM` and `PM`. Models with `%` still use the native strftime formatter.

Fixed-point numeric masks accept `0` and `9`, a decimal point (`.` or `D`), grouping (`,` or `G`), an optional leading `$` and the `FM` prefix for compact output. Without `FM`, positive numbers reserve a space for the sign. Unsupported models such as `XXXX` raise an error. The one-argument form was not probed.

## Context functions

Source: Snowflake context functions category page. 38 rows: 3 run, 22 gaps, 13 unverified. Context values are session-shaped, so probes check that the call runs, not that the value matches a Snowflake session.

| Function | Status | Evidence |
| --- | --- | --- |
| CURRENT_DATE | Runs as written | Both the bare and parenthesized forms return the session date |
| CURRENT_TIME | Runs as written | Returns the session time |
| CURRENT_TIMESTAMP | Runs as written | Returns the session timestamp |
| CURRENT_USER | Gap | Fails: no field named current_user |
| CURRENT_DATABASE | Gap | Invalid function 'current_database' |
| CURRENT_SCHEMA | Gap | Invalid function 'current_schema' |
| CURRENT_SCHEMAS | Gap | Invalid function 'current_schemas' |
| CURRENT_WAREHOUSE | Gap | Invalid function 'current_warehouse' |
| CURRENT_ACCOUNT | Gap | Invalid function 'current_account' |
| CURRENT_ACCOUNT_NAME | Gap | Invalid function 'current_account_name' |
| CURRENT_ROLE | Gap | Invalid function 'current_role' |
| CURRENT_SESSION | Gap | Invalid function 'current_session' |
| CURRENT_TRANSACTION | Gap | Invalid function 'current_transaction' |
| CURRENT_REGION | Gap | Invalid function 'current_region' |
| CURRENT_VERSION | Gap | Invalid function 'current_version' |
| CURRENT_CLIENT | Gap | Invalid function 'current_client' |
| CURRENT_IP_ADDRESS | Gap | Invalid function 'current_ip_address' |
| CURRENT_AVAILABLE_ROLES | Gap | Invalid function 'current_available_roles' |
| ALL_USER_NAMES | Gap | Invalid function 'all_user_names' |
| GETDATE | Gap | Invalid function 'getdate'; CURRENT_TIMESTAMP runs |
| SYSDATE | Gap | Invalid function 'sysdate' |
| SYSTIMESTAMP | Gap | Invalid function 'systimestamp' |
| LOCALTIME | Gap | Fails: no field named localtime |
| LOCALTIMESTAMP | Gap | Fails: no field named localtimestamp |
| LAST_QUERY_ID | Gap | Invalid function 'last_query_id' |
| GETVARIABLE | Gap | Invalid function 'getvariable' |
| CURRENT_ORGANIZATION_NAME, CURRENT_ORGANIZATION_USER, CURRENT_SECONDARY_ROLES, CURRENT_STATEMENT, LAST_TRANSACTION, CURRENT_ROLE_TYPE | Unverified | Not probed; the probed session context names around them are absent |
| INVOKER_ROLE, INVOKER_SHARE, POLICY_CONTEXT, GET_CONDITION_QUERY_UUID | Unverified | Not probed; these describe Snowflake's share, policy, and alert machinery |
| SYS_CONTEXT and its subfunctions (IS_ROLE_IN_SESSION and family), SET_SYS_CONTEXT | Unverified | Not probed; the family reads Snowflake session state opensnow does not model |

## Bitwise expression functions

Source: Snowflake functions list, bitwise category. 6 rows, all gaps by name. DataFusion has the operations under other names (bitwise_and, bitwise_or, bitwise_xor, bitwise_not) and as operators.

| Function | Status | Evidence |
| --- | --- | --- |
| BITAND | Gap | Invalid function 'bitand' |
| BITOR | Gap | Invalid function 'bitor' |
| BITXOR | Gap | Invalid function 'bitxor' |
| BITNOT | Gap | Invalid function 'bitnot' |
| BITSHIFTLEFT | Gap | Invalid function 'bitshiftleft' |
| BITSHIFTRIGHT | Gap | Invalid function 'bitshiftright' |

## Data generation functions

| Function | Status | Evidence |
| --- | --- | --- |
| RANDOM | Runs as written | `RANDOM()` returns signed 64-bit integers. The probe checks the Arrow type and variation over 16 rows. Seeded calls are outside this probe. |
| RANDSTR | Gap | Invalid function 'randstr' |
| SEQ1, SEQ2, SEQ4, SEQ8 | Gap | SEQ1 probed: invalid function; the family only makes sense with GENERATOR, also a gap |
| GENERATOR | Gap | Table function form not implemented |

## What this means for the compat layer

The work falls in five buckets, in the order a migrant feels them:

1. Resolve the two operator decisions in the issue #60 results before changing integer division or bracket indexing. Keep the function probes as regression tests.
2. Extend the query rewrites to ARRAY_CONSTRUCT, OBJECT_CONSTRUCT and FLATTEN over arrays. The date arithmetic names and aliases already run in query sessions.
3. Register the Snowflake names where DataFusion already has the function: string_agg for LISTAGG (with WITHIN GROUP argument shaping), approx_distinct, ends_with, starts_with, chr for CHAR, uuid for UUID_STRING, levenshtein for EDITDISTANCE, flatten for ARRAY_FLATTEN, array_intersect for ARRAY_INTERSECTION, the bitwise names, the _AGG aggregate names, VARIANCE spellings and TRUNCATE. Each registration needs a probe of its own before it is claimed.
4. Decide time zone behavior for the three remaining date and time gaps. Numeric and boolean TO_ conversions also remain open.
5. The semi-structured family, which is a type decision before it is a function list: PARSE_JSON, a VARIANT value to land in, GET_PATH and colon access over it, and the OBJECT_ family. Until that decision lands, JSON in opensnow is text and every function in that chain is a gap.

## Exclusions

Named here so the counts above are not read as full Snowflake coverage:

- Cortex and AI functions (AI_COMPLETE, AI_AGG, COMPLETE, and the rest of the AI sections on the string and aggregate category pages): they call a hosted model service. opensnow issue #59 covers an AI layer separately.
- Geospatial functions and types (the ST_ family, TO_GEOGRAPHY, TO_GEOMETRY): no geospatial type exists in opensnow, and no spike has measured demand.
- SYSTEM$ functions (about 250 on the system functions page) and the information schema and history table functions: they administer a Snowflake account. There is no account to administer in opensnow's shape, and none of them appear in analytical workloads.
- System data metric functions (several hundred INVALID_, NULL_, and change-tracking functions on the alphabetical list): they belong to Snowflake's data quality monitoring feature, not to query workloads.
- File functions (BUILD_STAGE_FILE_URL and family): they name Snowflake stages, which opensnow does not have.
- Alert scheduling functions (SCHEDULED_TIME, LAST_SUCCESSFUL_SCHEDULED_TIME): Snowflake alert machinery.
- Structured type constructors and predicates beyond the probed representatives (structured ARRAY, OBJECT, and MAP forms): they depend on Snowflake's structured type system.
- Snowflake Scripting, stored procedures, UDF definition, and the DDL surface: covered, where at all, by docs/COMPATIBILITY.md and its scope note, not here.

# Check a Snowflake query in opensnow

For analysts moving a query from Snowflake or checking results in an existing worksheet.

Run these examples one at a time. Each uses literal values so you can check the result without connecting a table.

## Check division

1. Run `SELECT 7 / 2`. Two integers give an integer result of `3`.
2. Run `SELECT 7::DOUBLE / 2` to keep the fraction. You should see `3.5`.
3. Use `DIV0` when a zero divisor should give zero. It uses double precision and keeps missing inputs as NULL.

```sql
SELECT DIV0(10, 0) AS zero_result, DIV0(7, 2) AS ratio, DIV0(1, NULL) AS missing
```

You should see `0`, `3.5` and NULL. If a saved query uses `10 / NULLIF(0, 0)`, it still returns NULL. Change it to `DIV0(10, 0)` only if you want zero.

## Check array positions

1. Find the position of a value.

   ```sql
   SELECT ARRAY_POSITION(20, ARRAY[10, 20, 30]) AS position_found
   ```

   The result is `1`. The two-argument function starts counting at zero. You can also put the array first. A missing value gives NULL.

2. Add one when using that position inside square brackets. Brackets still start at one.

   ```sql
   SELECT (ARRAY[10, 20, 30])[2] AS second_value
   ```

   The result is `20`.

3. Use `ARRAY_SLICE` to select a range. The first position is zero. The slice stops before the end position.

   ```sql
   SELECT ARRAY_SLICE(ARRAY[1, 2, 3, 4], 1, 3) AS middle
   ```

   The result is `[2, 3]`. Negative positions count from the end.

4. Use `ARRAY_REMOVE` to remove every match. For example, `ARRAY_REMOVE(ARRAY[1, 2, 2, 3], 2)` gives `[1, 3]`.

## Check text and dates

1. Run a replacement with repeated matches.

   ```sql
   SELECT REGEXP_REPLACE('abc123', '[0-9]', '#') AS masked
   ```

   You should see `abc###`. The three-argument form replaces every match.

2. Check how your query handles missing text. `CONCAT('a', NULL)` gives NULL. Use `COALESCE` on a missing part if you want an empty string instead.
3. Use `SUBSTRING('abcdef', -2)` or `SUBSTR('abcdef', -2)` to get `ef`. A negative length in `LEFT` or `RIGHT` gives an empty string.
4. Check the date type and display format separately.

   ```sql
   SELECT DATE_TRUNC('month', DATE '2024-04-05') AS month_start,
          TO_CHAR(DATE '2024-04-05', 'Mon DD, YYYY') AS label,
          TO_CHAR(1234.5, 'FM9,999.00') AS amount
   ```

   The first column is a date, `2024-04-01`. The text columns read `Apr 05, 2024` and `1,234.50`. The `FM` prefix removes padding. Only a subset of format models is supported.

## Check random values

Run `SELECT RANDOM()` to generate a signed 64-bit integer. If an existing query expects a fraction between zero and one, use `RAND()`.

Last updated December 28, 2026

## Related articles

- [Run and save queries in a worksheet](../WORKSHEETS-UI.md)
- [Define a metric and get it certified](define-a-metric.md)
- [Check supported SQL functions and formats](../COMPATIBILITY-FUNCTIONS.md)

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

## Check dates and times

### Add time and count boundaries

```sql
SELECT DATEADD(day, 7, DATE '2024-02-23') AS next_week,
       DATEADD('month', -1, DATE '2024-03-31') AS last_month,
       DATEDIFF(month, '2024-01-31', '2024-02-01') AS months_crossed
```

You should see March 1, February 29 and `1`. Only one day passed in the last example, but it crossed into a new month. You can quote the unit or leave it unquoted. A negative count moves backward.

Use year, quarter, month, week, day, hour, minute or second. `TIMEADD` and `TIMESTAMPADD` work like `DATEADD`. `TIMEDIFF` and `TIMESTAMPDIFF` work like `DATEDIFF`. Adding hours, minutes or seconds to a date starts at midnight and gives a timestamp.

For a monthly report, decide whether the last day of a month should stay the last day.

```sql
SELECT ADD_MONTHS('2024-02-29', 1) AS keep_month_end,
       DATEADD(month, 1, DATE '2024-02-29') AS keep_day
```

The results are March 31 and March 29. Use `LAST_DAY` to find a month end, `NEXT_DAY` or `PREVIOUS_DAY` to find a weekday strictly after or before a date, and `MONTHS_BETWEEN` for a difference that can include part of a month.

### Check weekdays and reporting periods

```sql
SELECT DAYNAME('2024-03-15') AS weekday_name,
       MONTHNAME('2024-03-15') AS month_name,
       DAYOFWEEK(DATE '2024-03-17') AS sunday,
       DAYOFWEEKISO(DATE '2024-03-17') AS iso_sunday
```

You should see `Fri`, `Mar`, `0` and `7`. Weeks start on Monday. `WEEK` and `YEAROFWEEK` use Snowflake's default settings, which give the same results as `WEEKISO` and `YEAROFWEEKISO`. Near New Year, the week can belong to a different year. For example, January 1, 2021 falls in week 53 of 2020.

You can also use `YEAR`, `QUARTER`, `MONTH`, `DAY`, `DAYOFMONTH`, `DAYOFYEAR`, `HOUR`, `MINUTE` and `SECOND`. For seconds since January 1, 1970, `DATE_PART` accepts `'epoch'`, `'epoch_second'` and `'epoch_seconds'`.

To group events into 15-minute periods, run this example.

```sql
SELECT TIME_SLICE(TIMESTAMP '2024-02-15 12:37:03', 15, 'MINUTE') AS period_start
```

The period starts at 12:30. Add `'END'` as a fourth argument to get 12:45, the start of the next period.

### Build dates or read them from text

```sql
SELECT DATE_FROM_PARTS(2024, 2, 29) AS leap_day,
       TIME_FROM_PARTS(10, 30, 45) AS start_time,
       TO_TIMESTAMP('15/03/2024', 'DD/MM/YYYY') AS at_midnight,
       TRY_TO_DATE('2023-02-29') AS invalid_date
```

You should see February 29, 2024, the time 10:30:45, March 15 at midnight and NULL. `TIMESTAMP_FROM_PARTS` combines a date and time or takes year, month, day, hour, minute and second. Use valid parts. Month 13 or day 32 raises an error in opensnow.

`DATE('2024-03-15')`, `TIME('10:30:00')` and `TO_TIMESTAMP_NTZ` read values without a time zone. For messy text, use `TRY_TO_DATE`, `TRY_TO_TIME` or `TRY_TO_TIMESTAMP`. A missing or unreadable value gives NULL for that row. Only a subset of date and time formats is supported.

`CONVERT_TIMEZONE`, `TO_TIMESTAMP_LTZ` and `TO_TIMESTAMP_TZ` are unavailable. If your query depends on local time or an offset, converting it to a plain timestamp can change its meaning.

## Check random values

Run `SELECT RANDOM()` to generate a signed 64-bit integer. If an existing query expects a fraction between zero and one, use `RAND()`.

Last updated December 31, 2026

## Related articles

- [Run and save queries in a worksheet](../WORKSHEETS-UI.md)
- [Define a metric and get it certified](define-a-metric.md)
- [Check supported SQL functions and formats](../COMPATIBILITY-FUNCTIONS.md)

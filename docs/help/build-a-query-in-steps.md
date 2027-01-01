# Build a query step by step

For anyone whose query does several things at once and is getting hard to read or hard to check.

A long query can be split into named steps. Each step is a small query with a name. The next step reads the step before it, and a final select reads the last step. The whole thing runs as one statement, with one result and one cost.

## 1. Name the first step

Open **Worksheets** and start the statement with `WITH`. This guide uses the `orders` table from the other guides, with `region` and `total` columns. The first step adds up the orders in each region:

```sql
WITH regional AS (
  SELECT region, SUM(total) AS revenue
  FROM orders
  GROUP BY region
)
```

The step is called `regional`. From here on in this statement, that name works like a table with `region` and `revenue` columns.

## 2. Add a step that reads the first one

Put a comma after the first step and write the next one. This step keeps only the regions at 100 or more:

```sql
WITH regional AS (
  SELECT region, SUM(total) AS revenue
  FROM orders
  GROUP BY region
),
big AS (
  SELECT region, revenue
  FROM regional
  WHERE revenue >= 100
)
```

A step can read any step written before it. It cannot read a step written after it. If it tries, the statement fails.

## 3. Finish with a select

The last part is a plain select that reads the final step:

```sql
WITH regional AS (
  SELECT region, SUM(total) AS revenue
  FROM orders
  GROUP BY region
),
big AS (
  SELECT region, revenue
  FROM regional
  WHERE revenue >= 100
)
SELECT region, revenue FROM big ORDER BY region;
```

Select **Run**. With five orders spread over three regions, you see North with 360 and South with 235. West has 60, so the second step leaves it out.

![A worksheet showing the step-by-step query, with North and South in the results and the cost below them](images/steps/01-worksheet.png)

The whole statement is one run. It gets one cost line under the results and one record in **History**, not one per step.

![History with three runs, the step-by-step query at the top as one run with its own cost](images/steps/02-history.png)

## 4. Build a series of numbers

Add `RECURSIVE` after `WITH` when a step needs to read itself. This example builds the numbers 1 to 5, one row at a time:

```sql
WITH RECURSIVE nums AS (
  SELECT 1 AS n
  UNION ALL
  SELECT n + 1 FROM nums WHERE n < 5
)
SELECT n FROM nums ORDER BY n;
```

The first select is the starting row. The second select reads the step itself and adds the next row, and the condition at the end is what stops it. Leave the condition out and the statement has no way to finish.

## Good to know

- A step can be read more than once. The final select can join a step to itself, or read it again inside a smaller select, for example to compare each region with the average region.
- You can name a step's columns in parentheses, like `WITH totals(region_name, revenue) AS (...)`. The names in the list replace the names the step would have had.
- If a step has the same name as a table, the step wins inside this statement. Steps written before it still read the real table.
- Steps last for one statement only. Nothing is saved when the run ends. To use the same steps again, save the worksheet. To give a calculation a name your whole team can use, save it as a metric instead.
- Steps go in front of a select. A statement that changes data, such as an insert, update, delete or merge, cannot start with steps. opensnow turns it away.

Last updated January 1, 2027

## Related articles

- [Create a table and add your data](create-a-table.md)
- [Save, find, and reuse your queries in worksheets](work-with-worksheets.md)
- [Define a metric and get it certified](define-a-metric.md)

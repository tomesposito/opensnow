# Filter rows and add them up

For anyone who wants only some of the rows in a table, or one row per group with the group's totals: orders from one region, or how much each customer spent in all.

A filter keeps the rows that match a test you write. A group folds rows that share a value into one row, so you can count them and add them up. The two work together in one query, and the query costs the same as any other: one run, one cost line.

This guide uses an `orders` table with `id`, `customer`, `region` and `total`. Ada has three orders (120, 240 and 90, all in North), Ben has two (85 and 85, both in South), and Cyd has one (60, in West).

## 1. Keep only the rows you want

Open **Worksheets** and put the test after `WHERE`:

```sql
SELECT id, customer, region, total
FROM orders
WHERE region = 'North'
ORDER BY id;
```

Select **Run**. You get Ada's three orders and nothing else. The other rows are still in the table. They just do not appear in this result.

Add a second test with `AND` when both have to hold:

```sql
SELECT id, customer, region, total
FROM orders
WHERE region = 'North' AND total >= 100
ORDER BY id;
```

Now only two rows come back: Ada's 120 and her 240. Her 90 is in North, but it is under 100, so it drops out.

![A worksheet showing the two North orders of 100 or more, and the cost below the results](images/filter/01-worksheet.png)

Tests can compare in the usual ways: `=` for an exact match, `>=` and `<` for sizes, and `<>` for not equal. Join tests with `AND` when all of them must hold, or with `OR` when any one is enough. `region IN ('South', 'West')` matches either value in the list, `total BETWEEN 80 AND 130` matches the range including both ends, and `customer LIKE 'A%'` matches text that starts with A.

## 2. Add up each group

Put `GROUP BY` after the filter and ask for a count or a sum in the select list:

```sql
SELECT customer, COUNT(*) AS orders_count, SUM(total) AS spent
FROM orders
GROUP BY customer
ORDER BY spent DESC;
```

You get one row per customer instead of one row per order: Ada with 3 orders and 450 spent, Ben with 2 and 170, and Cyd with 1 and 60. `ORDER BY spent DESC` puts the biggest total first.

![A worksheet showing one row per customer, with the order count and the total spent, biggest first](images/filter/02-grouped.png)

Group by any column. `GROUP BY region` gives one row per region: North with 3 orders and 450, South with 2 and 170, West with 1 and 60. Next to a sum you can ask for the average, the smallest and the biggest value in the group: `AVG(total)`, `MIN(total)` and `MAX(total)`. Ada's average order is 150, her smallest is 90 and her biggest is 240.

Every column in the result has to be a group column or a value you add up. A query that asks for `customer` and `total` while grouping by customer alone fails, because one customer has several totals and the query cannot pick one. Add the column to the group, or wrap it in a sum, an average or a similar function.

## 3. Keep only the groups you want

`WHERE` tests rows before they are grouped. To test a group after it is added up, put the test in `HAVING`:

```sql
SELECT customer, SUM(total) AS spent
FROM orders
GROUP BY customer
HAVING SUM(total) > 100
ORDER BY customer;
```

Ada (450) and Ben (170) come back. Cyd (60) does not, because her whole group adds up to 100 or less. The count works the same way: `HAVING COUNT(*) >= 2` keeps only the customers with at least two orders, Ada and Ben.

The two tests combine. Filter the rows first, then group what is left, then test the groups:

```sql
SELECT region, SUM(total) AS spent
FROM orders
WHERE total >= 85
GROUP BY region
HAVING SUM(total) > 200
ORDER BY region;
```

Cyd's 60 never reaches a group, South adds up to 170 and drops out at the group test, and only North comes back, with 450.

Add `LIMIT` at the end when you only want the first few groups. The grouped query in step 2 with `LIMIT 2` returns Ada and Ben, the two biggest totals, and leaves Cyd out.

## Good to know

- A filter or a group only shapes the result of the one query. Neither one changes the table. Save the worksheet to run the same query again.
- `COUNT(DISTINCT customer)` counts each customer once, however many orders they placed: 3 in this table. `SELECT DISTINCT region` on its own lists each region once.
- Text tests are exact about case. `region = 'north'` matches nothing in this table, because the stored value is `North`.
- To keep every row but label each one with its group's total, use a window function instead of a group.

Last updated January 2, 2027

## Related articles

- [Rank rows and add totals inside a query](rank-and-total-rows.md)
- [Combine data from two tables](combine-two-tables.md)
- [Save, find, and reuse your queries in worksheets](work-with-worksheets.md)

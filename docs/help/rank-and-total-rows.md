# Rank rows and add totals inside a query

For anyone who wants each row to carry its place in a group, or its group's total, without losing the row itself: each customer's biggest order, or every order next to that customer's total spending.

A window function does its math across a group of rows but keeps every row in the result. You write the function, then `OVER`, then in brackets the group (`PARTITION BY`) and the order inside the group (`ORDER BY`). Grouping a result the usual way gives you one row per group. A window function gives you all the rows back, each one labeled with what the math found.

This guide uses an `orders` table with `id`, `customer`, `region` and `total`. Ada has three orders (120, 240 and 90), Ben has two (85 and 85), and Cyd has one (60).

## 1. Number each customer's orders by size

Open **Worksheets** and add `ROW_NUMBER()` with a window that groups by customer and orders each group by total, biggest first:

```sql
SELECT id, customer, total,
  ROW_NUMBER() OVER (PARTITION BY customer ORDER BY total DESC) AS place
FROM orders
ORDER BY customer, place;
```

Select **Run**. Each customer's orders are numbered from 1: Ada's 240 is place 1, her 120 is place 2, her 90 is place 3. The numbering starts over for each customer. Ben's two orders are both 85, and they still get different numbers, 1 and 2. A row number never ties.

![A worksheet showing each order with its place inside its customer, and the cost below the results](images/windows/01-worksheet.png)

## 2. Put the group total on every row

Change the function to `SUM` and drop the order inside the window:

```sql
SELECT id, customer, total,
  SUM(total) OVER (PARTITION BY customer) AS customer_total
FROM orders
ORDER BY customer, id;
```

Every one of Ada's rows now shows 450, her whole total, next to the order itself. Ben's rows show 170 and Cyd's shows 60. You still get all six rows. That is the difference from grouping: a grouped query would return one row per customer and the single orders would be gone.

Add an `ORDER BY` inside the window and the sum builds up row by row instead. `SUM(total) OVER (PARTITION BY customer ORDER BY id)` gives Ada 120 on her first order, 360 after her second, and 450 after her third: a running total.

## 3. Keep only the top row in each group

Add `QUALIFY` after `FROM` to filter on the window result, the way `WHERE` filters on columns:

```sql
SELECT id, customer, total
FROM orders
QUALIFY ROW_NUMBER() OVER (PARTITION BY customer ORDER BY total DESC) = 1
ORDER BY customer;
```

You get one row per customer: the biggest order. Ada's 240, one of Ben's 85s, and Cyd's 60. When two rows tie for first place, like Ben's two orders at 85, one of them is kept and the other is not. The query does not promise which one.

![A worksheet showing only the biggest order for each customer, and the cost below the results](images/windows/02-top-order.png)

## Good to know

- `RANK()` numbers rows too, but tied rows share a number. Ben's two orders at 85 both get rank 1. Use `ROW_NUMBER()` when every row needs its own number, and `RANK()` when ties should stay tied.
- `LAG(total) OVER (PARTITION BY customer ORDER BY id)` reads the value from the row before, so each order can sit next to the same customer's previous order total. The first row in each group has nothing before it, so that spot comes back empty.
- Leave `PARTITION BY` out and the window is the whole result. `SUM(total) OVER ()` puts the grand total, 680 here, on every row.
- A window function only shapes the result of the one query. It does not change the table. Save the worksheet to run the same ranking again.

Last updated January 1, 2027

## Related articles

- [Combine data from two tables](combine-two-tables.md)
- [Build a query step by step](build-a-query-in-steps.md)
- [Save, find, and reuse your queries in worksheets](work-with-worksheets.md)

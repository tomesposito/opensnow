# Combine data from two tables

For anyone whose answer needs columns from two tables at once, like each order next to the city of the customer who placed it.

A join reads two tables together. You name the column the two tables share, and opensnow lines up the rows that match on it. The result is one table with columns from both, and it costs the same as any other query: one run, one cost line.

This guide uses two tables. `customers` has `name` and `city`. `orders` has `id`, `customer`, `region` and `total`. The shared column is the customer name: `customers.name` on one side, `orders.customer` on the other.

## 1. Join on the shared column

Open **Worksheets** and write a select that names both tables, with `JOIN` and the match after `ON`:

```sql
SELECT orders.id, customers.name, customers.city, orders.total
FROM orders
JOIN customers ON customers.name = orders.customer
ORDER BY orders.id;
```

Select **Run**. Each order comes back with the city of its customer. With four customers and five orders, you see four rows. Ada appears twice because she placed two orders. Eli placed an order but is not in `customers`, so that order is left out. A plain join keeps only the rows that match on both sides.

![A worksheet showing the join query, with each order next to its customer and city, and the cost below the results](images/joins/01-worksheet.png)

Write each column with its table name in front, like `customers.city`. If a column name exists in both tables and you leave the table name off, the query fails. Short names work too: `FROM customers c JOIN orders o ON o.customer = c.name`.

## 2. Keep every row from one side

Put `LEFT JOIN` when you want every row from the first table, matched or not:

```sql
SELECT customers.name, customers.city, orders.id, orders.total
FROM customers
LEFT JOIN orders ON orders.customer = customers.name
ORDER BY customers.name, orders.id;
```

Now Dee appears too, even though she has no orders. Her order columns are empty. `RIGHT JOIN` does the same thing for the second table, and `FULL OUTER JOIN` keeps unmatched rows from both sides: Eli's order appears with an empty customer name.

## 3. Add up the joined rows

A join result works like any other result. Group it to add up each customer's orders:

```sql
SELECT customers.name, SUM(orders.total) AS spent
FROM customers
JOIN orders ON orders.customer = customers.name
GROUP BY customers.name
ORDER BY customers.name;
```

With the tables above you see Ada with 360, Ben with 85 and Cyd with 60. Dee is not there, because a plain join has no order rows for her to add up.

You can check both tables in the catalog before you write the join, to see the exact column names on each side.

![The catalog with the orders table open, showing its columns and sample rows, and the customers table in the list](images/joins/02-catalog.png)

## Good to know

- A match can repeat. If the shared value appears twice on each side, the result has four rows for it, one for each pairing. If a join returns more rows than you expected, check for repeats in the shared column on both sides.
- The match does not have to be a name. Any column both tables share, like a region or an id, works the same way.
- A join does not change either table. It only shapes the result of the one query. Save the worksheet to run the same join again.
- To give a calculation a name your whole team can use, save it as a metric instead of retyping the join.

Last updated January 1, 2027

## Related articles

- [Create a table and add your data](create-a-table.md)
- [Build a query step by step](build-a-query-in-steps.md)
- [Save, find, and reuse your queries in worksheets](work-with-worksheets.md)

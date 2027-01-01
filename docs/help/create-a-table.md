# Create a table and add your data

For anyone with a workspace who wants to store their own data in opensnow and query it.

You build a table with a statement in a worksheet, the same place you run queries. There is no upload button and no file import. Data goes in with statements too.

Creating and changing tables takes a sign-in with a token that has write access. Signing in with a password gives you read access only. Ask your admin which kind you have.

## 1. Create the table

1. Sign in with your write token.
2. Open **Worksheets**.
3. Write a create statement. Name the table, then list each column with its type:

   ```sql
   CREATE TABLE orders (
     id BIGINT NOT NULL,
     customer VARCHAR NOT NULL,
     region VARCHAR NOT NULL,
     total BIGINT NOT NULL
   );
   ```

4. Select **Run**.

Pick column types that match your data. Whole numbers use `BIGINT`, text uses `VARCHAR`, dates use `DATE`, and a yes or no value uses `BOOLEAN`. Add `NOT NULL` when a column must always have a value.

Choose the name and the columns with care. A table with the same name as one you already have fails, and there is no way in opensnow today to delete a table or change its columns.

## 2. Add rows

Write an insert statement. One statement can add several rows at once:

```sql
INSERT INTO orders VALUES
  (1, 'Ada', 'North', 120),
  (2, 'Ben', 'South', 85),
  (3, 'Cyd', 'North', 240);
```

Select **Run**. Values go in the same order as the columns in your create statement. Put text and dates in single quotes.

You can also fill a table from a query. Create the new table first, then run an insert that reads from another table:

```sql
INSERT INTO region_totals
SELECT region, SUM(total) FROM orders GROUP BY region;
```

## 3. Check what you added

Run a select statement for the table:

```sql
SELECT id, customer, region, total FROM orders ORDER BY id;
```

The rows show in the grid, with the row count and the cost below them. Every statement you run, including the create and the inserts, appears in **History** with its cost.

![A worksheet showing the rows of the new orders table, with the row count and cost below the rows](images/tables/01-worksheet.png)

Open **Navigate** and select the table. You see its columns and their types, and the first 5 rows as a sample.

![The new orders table in the catalog, with its columns, types, and sample rows](images/tables/02-catalog.png)

## 4. Change or remove rows

To change rows, run an update statement. To remove rows, run a delete statement:

```sql
UPDATE orders SET total = 130 WHERE id = 1;
DELETE FROM orders WHERE id = 2;
```

Keep the `WHERE` part. Without it, the statement changes or removes every row in the table.

Two things to know: an insert cannot hand a value back to you, and it cannot skip a row that is already there. If you need either, check the table with a select first, then write the insert for the rows that are missing.

Last updated January 1, 2027

## Related articles

- [Add or update rows in one statement](merge-rows.md)
- [Sign in and run your first query](get-started.md)
- [Save, find, and reuse your queries in worksheets](work-with-worksheets.md)
- [Connect to data someone shared with you](connect-shared-data.md)

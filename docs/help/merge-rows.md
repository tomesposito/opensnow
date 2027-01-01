# Add or update rows in one statement

For anyone who gets a fresh set of rows and wants to fold it into a table they already have, without writing a separate update and insert.

A merge statement compares a source with your table, row by row. Rows that match can be updated or removed. Rows that do not match can be added. One statement does the whole job.

Merging takes a sign-in with a token that has write access. Signing in with a password gives you read access only. Ask your admin which kind you have.

## 1. Put the new rows in a source

The source can be a table you already have, or a small set of rows written inside the statement. This guide uses a table called `incoming` with the same columns as `orders`. One row changes an order that is already there. Two rows are new:

```sql
CREATE TABLE incoming (
  id BIGINT NOT NULL,
  customer VARCHAR NOT NULL,
  region VARCHAR NOT NULL,
  total BIGINT NOT NULL
);
INSERT INTO incoming VALUES
  (2, 'Ben', 'South', 95),
  (4, 'Dee', 'West', 60),
  (5, 'Eli', 'South', 150);
```

## 2. Write the merge statement

Open **Worksheets** and write the statement. Name your table first, then the source, then how the rows match. After that, say what happens to a matching row and what happens to a row with no match:

```sql
MERGE INTO orders AS o
USING incoming AS i ON o.id = i.id
WHEN MATCHED THEN UPDATE SET o.total = i.total
WHEN NOT MATCHED THEN INSERT (id, customer, region, total)
  VALUES (i.id, i.customer, i.region, i.total);
```

Select **Run**. In this example, the row for Ben gets its new total, and the rows for Dee and Eli are added. The statement returns no rows itself. Run a select to see the result, in step 3.

You can also remove matching rows instead of updating them. Use a delete clause, with a condition if only some matches should go:

```sql
MERGE INTO orders AS o
USING incoming AS i ON o.id = i.id
WHEN MATCHED AND o.total >= 300 THEN DELETE
WHEN MATCHED THEN UPDATE SET o.total = i.total;
```

## 3. Check the result

Run a select statement for the table:

```sql
SELECT id, customer, region, total FROM orders ORDER BY id;
```

The grid shows the updated and added rows together, with the row count and the cost below them. The merge itself also appears in **History** with its own cost.

![A worksheet showing the orders table after the merge, with the updated row and the two new rows, and the cost below the rows](images/merge/01-worksheet.png)

Open **Navigate** and select the table to see the same rows as a sample, next to the source table in the list.

![The orders table in the catalog after the merge, with its columns and sample rows, and the incoming table in the list](images/merge/02-catalog.png)

## Good to know

- Clauses run in the order you write them. The first clause that matches a row is the one that applies, so put the specific cases first and the general case last.
- If one source row matches the same row in your table more than once, the statement fails and changes nothing. Check the source for duplicate match values before you run it.
- A merge that matches nothing and adds nothing changes nothing. That is fine, and it is not an error.
- The source is one table or one set of rows written inside the statement. You cannot join several source tables in one merge.
- Columns you leave out of the insert list get no value. If one of those columns must always have a value, the statement fails and changes nothing.
- A merge cannot hand rows back to you as it runs, and it cannot remove rows from your table just because they are missing from the source. Write a delete clause for the rows you want gone.

Last updated January 1, 2027

## Related articles

- [Create a table and add your data](create-a-table.md)
- [Save, find, and reuse your queries in worksheets](work-with-worksheets.md)
- [See what your queries cost](read-usage-and-costs.md)

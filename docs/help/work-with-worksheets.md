# Save, find, and reuse your queries in worksheets

For anyone who runs queries more than once and wants to keep them, find them again, and read the results without guessing.

A worksheet is one saved query. Worksheets are saved on the server for your workspace and your sign-in, so they are there when you come back. This guide goes deeper than the first-query guide. If you have not run a query yet, start there and come back.

## 1. Find a table in the catalog

1. Open **Navigate**.
2. Look through the table list on the left, or type in **Search catalog** and select **Search**. Search matches table names and column names, and it does not care about capital letters.
3. Select a table.

The table page shows its columns and their types, and the first 5 rows as a sample.

![The catalog with the orders table open, showing its columns and the first sample rows](images/worksheets/01-catalog.png)

The sample is a real query. It runs the same way your queries run, it appears in **History**, and its line under the sample shows what it cost. The table page shows columns and sample rows only. It does not show a total row count or a table size.

## 2. Run a query and read the result

1. Open **Worksheets**.
2. Write your query in the editor. Table names are set to your workspace for you.
3. Select **Run**, or press Ctrl + Enter.

While the query runs, the page shows how long it has been running and your workspace totals so far. There is no exact cost for the running query yet, because that number is only written when the query finishes. There is no cancel button.

When it finishes, the results show as a grid. The line below the grid shows the row count, the time the query took, the size of the result, the computing time, the exact cost, and the record number for that run.

![A worksheet result grid with the row count, time, and cost below the rows](images/worksheets/02-results.png)

To keep the rows in a file, select **Download CSV**. The file is made in your browser from the grid you see, and it is named results.csv.

## 3. Save a worksheet and use it again

1. Write the query and give the worksheet a name in the name box.
2. Select **Save worksheet**.

The worksheet now appears in the list on the left.

![The saved worksheets list with two saved worksheets, one of them open in the editor](images/worksheets/03-saved.png)

To use it again, select its name in the list. The name and the query load into the editor. Select **Run** to run it.

To change a saved worksheet, open it, edit the name or the query, and select **Save worksheet** again. Saving updates the same worksheet. It does not make a copy.

To start a new one, select **+ New worksheet**. To remove one, open it and select **Delete**. Deleting removes the saved worksheet. It does not delete any table, and your past runs stay in **History**.

Your worksheets are yours. Other people in the same workspace do not see them, and you do not see theirs.

## 4. Add a chart to a result

1. Run the query.
2. Select **Add chart**.
3. Pick a chart type: bar, line, area, scatter, pie, heatmap, or table.
4. Pick the fields for the two axes, and a grouping field if you want one.
5. Select **Save chart**.

The chart saves with the worksheet, so saving a chart also saves the query as it is now. After that, a **Chart** tab sits next to **Results** above the grid. A saved chart is also what a dashboard tile shows. See the dashboard guide below.

## 5. When a query fails

A failed query shows a red panel with the reason. When the run was recorded, the panel shows its record number, its status, and its cost. A query that is turned away before it runs has no record and no cost.

If your workspace has reached its limit, the panel is amber instead and says so. Queries pause until an admin raises the limit. Your data and your worksheets are unchanged.

One more limit to know: signing in with a password gives you read access, so worksheets on that sign-in run read queries. Running a statement that changes data takes a sign-in with a token that has write access. Ask your admin which kind you have.

## 6. Find a past run in History

1. Open **History**.
2. Find the run. Each row shows the time, the start of the query, its status, the rows it returned, how long it took, and what it cost.
3. Select **Re-run** on that row.

The query loads into a new worksheet named Untitled (from history). It does not run on its own. Check it, then select **Run**.

If your session ends while you work, sign in again the same way. Your saved worksheets and your history are still there.

Last updated December 28, 2026

## Related articles

- [Sign in and run your first query](get-started.md)
- [See what your queries cost](read-usage-and-costs.md)
- [Build a dashboard from your worksheets](build-a-dashboard.md)

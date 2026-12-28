# See what your queries cost

For anyone who runs queries in an opensnow workspace and wants to know what they cost, one by one and in total.

Every query leaves a cost record. You can read the cost of the query you just ran, and the running total for your whole workspace, without asking an admin.

## 1. Read the cost of the query you just ran

1. Open **Worksheets** and run a query.
2. Look at the line below the results.

The line shows the row count, how long the query took, the data it returned, the computing time it used, and its cost. The record number at the end is this run's number in your workspace's records.

![Worksheet results with the cost line below them, showing rows, time, computing time, cost and the record number](images/usage/01-worksheet-cost.png)

While a query is still running, that line counts the seconds and shows your workspace's total so far. The exact cost of the running query appears when it finishes. opensnow does not guess a cost mid-run.

## 2. See every run and the total

1. Open **History** at the top.
2. Read the line at the top. It gives the number of queries and the total cost for your workspace.
3. Read down the list. Each row is one run: when it ran, the query text, whether it finished, how many rows it returned, how long it took, and what it cost.

![Query history with the query count and total cost at the top, and one row per run with its own cost](images/usage/02-history.png)

History shows only your workspace's runs. Table changes count as runs too, so creating a table or adding rows appears in the list with its cost.

To run a past query again, select **Re-run** on its row. The query loads into a worksheet. Check it, then select **Run**.

## 3. What the dollar number means

The cost is measured, not estimated. opensnow times each query and charges its computing time at one set rate. Small queries cost fractions of a cent, and the line shows the full small number instead of rounding it to zero.

The dollar figure is the cost of running the query. It is not an invoice, and there is no bill page in opensnow. If your workspace has a spending limit set by your admin, a query that would pass the limit stops and says so. Ask your admin if you need the limit raised.

If a query used AI functions, its row in History also shows how many calls it made and the token counts the provider reported. Your provider bills for those calls on its own account, separate from the cost here.

Last updated December 28, 2026

## Related articles

- [Sign in and run your first query](get-started.md)
- [Turn on AI functions with your own provider](turn-on-ai-functions.md)
- [Check a Snowflake query in opensnow](check-snowflake-queries.md)

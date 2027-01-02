# Release notes

## January 2, 2027

### New

- [Filter rows and add them up](filter-and-add-up-rows.md). Keep only the rows that match your tests, fold rows into groups with counts and totals, and keep only the groups you want.

## January 1, 2027

### New

- [Combine data from two tables](combine-two-tables.md). Line up rows from two tables on the column they share, keep unmatched rows when you need them, and add up the combined result.
- [Rank rows and add totals inside a query](rank-and-total-rows.md). Number each row inside its group, put the group total on every row, build a running total, and keep only the top row in each group.
- [Build a query step by step](build-a-query-in-steps.md). Split a long query into named steps, read each step from the next one, and run the whole thing as one statement with one cost. A step can even read itself to build a series of numbers.
- [Add or update rows in one statement](merge-rows.md). Fold a fresh set of rows into a table you already have: matching rows are updated or removed, and new rows are added, all in one statement.
- [Create a table and add your data](create-a-table.md). Build a table in a worksheet, add rows with one statement or from a query, and change or remove rows. The guide also says plainly what is not there yet: no file upload, and no way to delete a table or change its columns.

## December 31, 2026

### New

- You can now [use Snowflake date and time functions](check-snowflake-queries.md) to add days, count month boundaries and group events into reporting periods. Use `TRY_TO_DATE`, `TRY_TO_TIME` or `TRY_TO_TIMESTAMP` to keep a query running when a row contains unreadable text.

### Fixed

- When the combined results are very large, a [dashboard refresh](build-a-dashboard.md) now stops early instead of trying to load everything at once. Skipped tiles tell you they did not run.
- [Charts](add-a-chart.md) now keep groups with different large numbers or decimals separate. If a chart rounds a value to draw it, a note tells you where to find the exact value.
- The server now refuses to start on a network address without encryption for [BI tool connections](connect-bi-tool.md). This prevents passwords and tokens from being sent in the clear by mistake.
- When a step in a `WITH` query reuses a table name, earlier steps now read the right table.
- If storage was unavailable during the first query after a restart, your workspace could lose access to its tables until another restart. You can now retry the query as soon as storage recovers.

## December 30, 2026

### New

- [Choose a workspace size](accounts-and-settings.md). Admins can now give big joins and reports more memory than the small default allows. They can also choose how many queries can run at once, at setup or later.

### Fixed

- [BI tools](connect-bi-tool.md) now see the same column types when browsing a table and reading its results. Previously, a tool could misread the precision of a number or generate a query that failed on a binary column.
- Very large whole numbers without a sign now reach your [BI tool](connect-bi-tool.md) exactly. Numbers bigger than about 9.2 quintillion used to arrive labeled as a smaller kind of number that cannot hold them, so some tools rejected them or read them wrong. They now arrive as an exact decimal value of any size.
- Idle [BI tool connections](connect-bi-tool.md) now close automatically. The server also limits how much data it holds for each connection while a tool reads results, leaving more room for other people to run queries.
- Creating several workspaces at the very same moment could fail for one of them with a message saying the name was already taken, even when it was not. Workspaces created at the same moment now each get their own space, and that message now only appears when the name really is taken.

## December 29, 2026

### New

- [Add a chart to your results](add-a-chart.md). Turn a query result into a bar, line, area, scatter, pie, or heatmap chart: pick the fields, watch the preview, and save the chart with the worksheet so a dashboard shows it too.

### Fixed

- Queries that build a result step by step with `WITH` now run on every path: in a worksheet, through a connected tool, and through an agent. Before, a step name was mistaken for a table name and the query failed with a table-not-found error.
- If another writer saves a change to the same table while a `MERGE` or an `UPDATE` with `FROM` is running, the statement now stops with an error instead of losing the other writer’s change.
- A `MERGE` statement with multiple `WHEN MATCHED` update clauses now applies only the first matching clause to each row. Columns that clause leaves unchanged keep their original values.
- [Connect your BI tool](connect-bi-tool.md). A token that your admin revokes, or that expires, now stops working right away, even on a BI tool connection that was already open. Before, that connection kept working until it was closed.
- [Connect your BI tool](connect-bi-tool.md). Values your tool sends for a text column now keep their exact characters. A code like 00123 or +00123 used to lose its leading zeros and sign when a tool sent it as a query value, so a lookup could match the wrong row. Numbers still work as numbers.

## December 28, 2026

### New

- [Sign in and run your first query](get-started.md). A short guide for anyone who just got access: what to ask your admin for, how to sign in with a password or a token, what an empty workspace means, and how to run a first query and read its cost.
- [See what your queries cost](read-usage-and-costs.md). Read the cost of the query you just ran, see every run and the workspace total in History, and learn what the dollar number means.
- [Turn on AI functions with your own provider](turn-on-ai-functions.md). Admins can connect a provider or a local model server. Summarize text, score sentiment, pick a label or ask a question from SQL. Check History for each query’s calls and reported tokens.
- [Your account and workspace settings](accounts-and-settings.md). How you get an account, how to sign in and out, what your admin controls, what to do when you are locked out or your workspace reaches its limit, and why there is no bill to pay inside the product.
- [Build a dashboard from your worksheets](build-a-dashboard.md). Pin saved worksheets to one page, refresh every tile at once or one at a time, set the tile order, and see what each refresh cost.
- [Save, find, and reuse your queries in worksheets](work-with-worksheets.md). Find a table in the catalog, read a result and its cost, save and reopen a worksheet, download results as a file, and load a past run back from History.
- [Connect your BI tool](connect-bi-tool.md). Query opensnow from a BI tool or any app that connects to PostgreSQL: the four values to enter, how to find your tables, and where to see what each query cost.
- [Connect your AI agent](connect-your-ai-agent.md). Point an agent app at your workspace with a token, or run opensnow on your own machine for the agent. See what the agent can do, what its queries cost, and how to keep it read-only.

### Fixed

- [Check division and array positions in a Snowflake query](check-snowflake-queries.md). `DIV0` gives zero for a zero divisor. Array searches and slices start at zero, and `ARRAY_REMOVE` removes every match. Square brackets still start at one.
- [Check text and dates](check-snowflake-queries.md). Replacements cover every match, missing text carries through `CONCAT`, and negative positions count from the end in `SUBSTRING`. Negative lengths in `LEFT` and `RIGHT` give empty strings. Truncating a date keeps it a date, and `TO_CHAR` recognizes common date and number formats.
- [Check random values](check-snowflake-queries.md). `RANDOM()` gives a signed 64-bit integer. Use `RAND()` for a fraction.

## December 26, 2026

### New

- [Connect to data someone shared with you](connect-shared-data.md). Paste the address, catalog name and token you received. Browse the shared tables, run a query and see what it costs.
- Open the [help center](/help) from the sign-in page or the top bar to read guides and release notes. You can read them without signing in.
- [Define a metric once and get it certified](define-a-metric.md). Your team and its agents can use the same calculation in queries. Worksheets and agents show which version ran and whether an admin certified it. You can also save shared terms and export all your definitions as plain text.

# Build a dashboard from your worksheets

For anyone who runs the same worksheets again and wants to see their results together on one page and refresh them all at once.

A dashboard is a page of tiles. Each tile is one saved worksheet. Opening the dashboard starts a refresh.

## 1. Save the worksheets first

A dashboard can only use saved worksheets.

1. Open **Worksheets** and run your query.
2. Give the worksheet a name and select **Save worksheet**.
3. To show a chart on the tile, select **Add chart**, pick a chart type and the fields, then select **Save chart**. The chart and the query save together.
4. Repeat for each worksheet you want on the page. A worksheet with no chart shows as a table on its tile.

## 2. Create the dashboard

A dashboard can hold at most 24 tiles. You can start in either place.

From a worksheet:

1. Open the saved worksheet.
2. Select **Pin to dashboard**.
3. Pick an existing dashboard and select **Pin worksheet**. Or pick **New dashboard…** and the new dashboard form opens with this worksheet already checked. Name it and select **Save dashboard**.

From the dashboard list:

1. Open **Dashboards**.
2. Select **New dashboard**.
3. Enter a name.
4. Check the worksheets you want. Use **Move up** and **Move down** to set their order.
5. Select **Save dashboard**.

![The dashboard list, showing one dashboard with its tile count, when it was last refreshed, and what that refresh cost](images/dashboards/01-list.png)

The list shows each of your dashboards with its tile count. After a dashboard has run, the list also shows when it last refreshed and what that refresh cost.

## 3. Read and refresh the dashboard

1. Select **Open** on the dashboard.
2. Wait while the tiles refresh in order.
3. Read each tile. A tile with a chart shows the chart. A tile without one shows its results as a table. The line under each tile shows when it refreshed and what that run cost.

![A dashboard with two tiles: a bar chart of revenue by region and a table of orders, each with its refresh time and cost](images/dashboards/02-dashboard.png)

To update the page, select **Refresh all**. To update one tile only, select **Refresh** on that tile.

When you open a dashboard or select **Refresh all**, the refresh stops after the combined results reach 100,000 rows or 8 MiB. You keep the results of the tiles that ran. Each remaining tile says “dashboard refresh budget exceeded: this tile did not run.” You pay nothing for skipped tiles. Select **Refresh** on a skipped tile to run it on its own.

Each refresh runs the worksheet as it is saved now. If you changed the query or the chart on the worksheet, the tile picks up the change on the next refresh.

## 4. Change or delete a dashboard

1. Open the dashboard and select **Edit dashboard**.
2. Change the name, check or uncheck worksheets, or set their order with **Move up** and **Move down**.
3. Select **Save dashboard**.

![The Edit dashboard form, with both worksheets checked and Move up and Move down buttons to set their order](images/dashboards/03-edit.png)

To remove the dashboard, select **Delete dashboard** in the same form and confirm. Deleting a dashboard does not delete its worksheets. They stay saved and you can pin them again.

## 5. If a tile fails

If a single result is larger than 1 MiB, the tile fails to refresh. Try returning fewer rows or columns.

A tile that fails keeps its last good result and says so. The line under the tile shows the cost of the failed run when one was recorded. Fix the worksheet, then select **Refresh** on the tile.

Dashboards are yours. They belong to your sign-in in your workspace, and other people in the workspace do not see them. Each tile run costs the same as running that worksheet on its own. See the guide below for how the cost line works.

Last updated December 31, 2026

## Related articles

- [Sign in and run your first query](get-started.md)
- [See what your queries cost](read-usage-and-costs.md)
- [Define a metric and get it certified](define-a-metric.md)

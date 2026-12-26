# Define a metric and get it certified

For analysts and admins who want to define a number once so every agent and worksheet uses the same calculation.

You need a write token to save a metric. An admin with a write token can
certify it. If you signed in with a password, you can read definitions,
export them and run queries.

## Save a draft

1. Sign in with a write token.
2. Open **Definitions**. Everyone in your tenant sees the same list. A green **Governed** badge means an admin certified that version.

   ![Definitions showing metrics and a term, their versions, draft or governed status, and who certified them](images/definitions/02-list.png)

3. Select **New definition**.
4. Enter the definition as plain text. This example assumes an `orders` table with `region`, `amount` and `status` columns.

   ```text
   name: net_revenue
   kind: metric
   meaning: Money kept from orders after refunds.
     Excludes orders with a refunded status.
   sql:
     SELECT region, SUM(amount) AS net_revenue
     FROM orders
     WHERE status <> 'refunded'
     GROUP BY region
   ```

   Use a name of up to 63 letters, digits or underscores, starting with a letter or underscore. Use one read-only query with plain table names. Leave out the namespace and references to other metrics.

   ![New definition with the text on the left and a preview of the parsed fields on the right](images/definitions/03-new.png)

5. Select **Save draft**. Everyone can try the metric immediately. Results flag it as a draft until an admin certifies it.

## Check the number and request certification

1. Open **Worksheets**.
2. Enter a query that uses the metric as a table.

   ```sql
   SELECT region, net_revenue
   FROM metrics.net_revenue
   ORDER BY net_revenue DESC
   ```

3. Select **Run**. A warning names any drafts in the result.

   ![A worksheet warning names the draft metric and version used for the result](images/definitions/07-draft.png)

4. Compare the totals with a known report for the same orders.
5. Ask an admin to review the metric by name and version.

## Certify the metric as an admin

1. Open the metric in **Definitions** with an admin write token.
2. Review the meaning and SQL against the calculation you approved.
3. Select **Certify**. The badge changes to **Governed** and the page shows who certified it and when.

   ![Certified net_revenue showing the version, certifier, Remove certification button and warning about saving edits](images/definitions/04-governed.png)

4. Run the worksheet again. **Definition used** shows the version and SQL that produced the result. The cost line covers the whole query.

   ![Worksheet results by region beside the governed definition used, with the cost below the rows](images/definitions/05-worksheet.png)

Saving an edit creates a new draft and clears certification. **Remove certification** returns the current version to draft without changing the text. Previous runs keep their version and status in **History**.

Last updated December 26, 2026

## Related articles

- [Run and save queries in a worksheet](../WORKSHEETS-UI.md)
- [Use a worksheet on a dashboard](../ANALYTICS.md)
- [Read the cost of a query](../METERING.md)

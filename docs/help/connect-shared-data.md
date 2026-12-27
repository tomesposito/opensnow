# Connect to data someone shared with you

For people who received a catalog address, a catalog name and a token.
You need an opensnow write token to connect or disconnect a catalog.
Once connected, anyone who can read your team's tables can read the share.

The provider needs to give opensnow temporary access to the files
when you run a query. You don't need your own storage account.

## 1. Paste the three values

1. Sign in with your opensnow write token. Open **Navigate** and select **Attach a catalog**.
2. Pick a short name, such as `acme_share`. You'll use it in queries.
   Start with a letter or underscore. Leave out spaces.
3. Paste the **Catalog address**, **Catalog name** and **Token** from the provider.
   Keep the token out of your worksheets. You won't see it again after you connect.
4. Choose **Ready-made token** if the provider told you to use the token as is.
   Otherwise, leave **Provider credential** selected. Enter the expiry date if you know it.
5. Select **Attach**. If the check fails, opensnow saves nothing. Check the three values and try again.

![The connection form with the provider's three values and the token hidden](images/shared/02-attach.png)

## 2. Find a shared table

Look for **External · read-only** in the catalog. Select a table to see
its columns, current version and sample rows. The sample runs a small
query and shows its cost. Select **Refresh list** when someone adds a table.
You can browse names with more than three parts, but you can't query them yet.

![A shared events table beside the team's orders table, with its source and sample rows](images/shared/03-catalog.png)

## 3. Run a query

Open **Worksheets**, enter the full table name from the catalog and select **Run**.
Each query reads the latest version available when it starts. You can read shared rows
and copy them into a table you own. You can't change the provider's table.

```sql
SELECT id FROM acme_share.db.events ORDER BY id
```

## 4. Check the cost

Look below the rows for **Cost** and the record number. Open **History** to find
the same run later. The cost covers the work opensnow did to run your query.
The provider pays for storing the shared files.

![Five rows in a worksheet with the cost and record number below them](images/shared/05-worksheet.png)

## If access stops

If the provider stops sharing or the token expires, the next query fails.
You get no partial results. Look for **Access failed** in **Navigate**.
Ask the provider for a new token, detach the catalog and connect again.
Use the same name to keep your worksheets working.

## Disconnect a catalog

In **Navigate**, select **Detach** beside the catalog and confirm.
This removes the saved token and the shared table names for your team.
The provider's data, your own tables and your query history stay in place.

Last updated December 27, 2026

## Related articles

- [Run and save queries in a worksheet](../WORKSHEETS-UI.md)
- [Read the cost of a query](../METERING.md)

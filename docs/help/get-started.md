# Sign in and run your first query

For anyone who just got access to an opensnow workspace and wants to see a first result.

There is no sign-up page. Your admin sets up the workspace and gives you the sign-in details. Ask for them before you start.

## 1. Get your sign-in details

You need one of these from your admin:

- A workspace name, a login and a password, or
- An API token.

Password sign-in gives you read and query access. Some actions need more. Creating a table needs a token with write access. Your admin can tell you which kind you have.

## 2. Sign in

1. Open your workspace address.
2. For password sign-in, enter the workspace name, your login and your password. Select **Sign in**.
3. For a token, select **Sign in with an API token instead**, paste the token and select **Sign in with token**.

![The sign-in card with workspace, login and password fields, and the link to sign in with an API token instead](images/start/01-sign-in.png)

A failed sign-in shows one message and does not say which detail was wrong. Check the three values and try again. If it keeps failing, ask your admin.

## 3. Look at your tables

You land on **Navigate**. A new workspace is empty. That is normal. Nothing is pre-filled, and no sample tables are waiting for you.

![A new workspace signed in, with the message that the warehouse is empty and no tables yet](images/start/02-empty.png)

When tables exist, they list on the left. Select a table to see its columns and a few sample rows.

## 4. Run your first query

1. Open **Worksheets**.
2. Replace the text in the editor with a query that needs no table:

   ```sql
   SELECT 'Hello' AS first_result
   ```

3. Select **Run**.

You should see one row with the word Hello. Below the rows, a line shows the row count, the time the query took and what it cost. Every run gets a record number on that line.

![A worksheet showing three rows from an orders table, with the row count, time and cost below the rows](images/start/03-first-query.png)

## 5. Query a table and find the run again

1. When a table exists, write its name in a query. Table names are set to your workspace for you. For example:

   ```sql
   SELECT * FROM orders LIMIT 100;
   ```

2. Select **Run**. Check the rows against what you expect.
3. Open **History** at the top to find the run again. History lists each query, its result and its cost. You can load a past query back into a worksheet from there.
4. Select **Save worksheet** to keep a query you will run again. Saved worksheets are kept for your workspace and your login.

## If sign-in ends while you work

Sessions expire. If opensnow asks you to sign in again, sign in the same way. Your saved worksheets and history are still there.

Last updated December 28, 2026

## Related articles

- [Check a Snowflake query in opensnow](check-snowflake-queries.md)
- [Connect to data someone shared with you](connect-shared-data.md)

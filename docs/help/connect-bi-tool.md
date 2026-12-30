# Connect your BI tool

For people who want to query opensnow from a BI tool or any other app
that connects to PostgreSQL. opensnow speaks the PostgreSQL protocol,
so a tool that works with PostgreSQL works with opensnow.

## 1. Get the connection details

Ask your admin for four things:

- The host and port of your opensnow server.
- Your workspace name.
- Your login.
- An API token for your workspace, or your account password.

A password lets the tool read only. A token can also write, if your
admin gave it write access. Use a token when the tool needs to load
or change data.

## 2. Create the connection in your tool

1. In your tool, add a new connection and pick PostgreSQL as the kind.
2. Enter the host and port your admin gave you.
3. Set the database to your workspace name.
4. Set the user to your login.
5. Set the password to your token, or to your account password.
6. If your admin told you the server uses TLS, set SSL to required
   and, if the tool offers it, verify the server certificate. A test
   server on your own machine may have no TLS. Only turn SSL off for
   that case.
7. Save the connection and use the tool's test button if it has one.

If the tool says "authentication failed", one of the four values is
wrong. Check the workspace name, the login and the token or password,
then try again.

## 3. Find your tables

Your tool reads the list of tables from opensnow. You see the same
tables as in the web catalog, with the same columns.

![The web catalog showing the orders table, its columns and sample rows](images/bi/01-catalog.png)

Some tools also ask for a schema before they show tables. Run this
query in the tool and use the value it returns:

```sql
SELECT current_schema();
```

## 4. Run a query and check the cost

1. Write a query in your tool and run it.
2. Read the rows in the tool, like any other database result.
3. To see what the query cost, sign in to opensnow on the web and
   open **History**. The run is there with its cost, next to the
   queries you ran in worksheets.

Queries from your tool follow the same rules as worksheets. They run
under your sign-in, they count toward your workspace limit, and each
one is priced the same way.

![History with four runs, including the revenue query run from a connected tool, each with its cost](images/bi/02-history.png)

## Good to know

- The server closes connections left idle for 10 minutes. Reconnect
  to keep working. If your tool reaches the server's connection limit,
  reduce the size of its connection pool.
- Each statement runs on its own. A BEGIN and COMMIT block does not
  make a group of statements succeed or fail together, and ROLLBACK
  cannot undo a write that already finished.
- COPY is not supported. Load data with INSERT statements, or ask
  your admin about other ways to bring data in.
- If your tool offers a choice of result format, pick text. Binary
  results are not supported.
- If your admin revokes your token, or your token expires, a
  connection that is already open stops working right away. Ask your
  admin for a new token and update the connection.

Last updated December 30, 2026

## Related articles

- [Sign in and run your first query](get-started.md)
- [Save, find, and reuse your queries in worksheets](work-with-worksheets.md)
- [See what your queries cost](read-usage-and-costs.md)

# Connect your AI agent

For people who use an AI agent app and want the agent to work with
the data in their opensnow workspace. opensnow speaks MCP, the
protocol agent apps use to call tools, so an agent that supports
MCP can connect.

## 1. Choose how the agent connects

There are two ways in:

- **Your team's workspace.** The agent connects over the network to
  your opensnow server. You give the agent the server address and a
  token.
- **Your own machine.** Run the opensnow program on your machine as
  the agent's server command, with a folder for its database:
  `opensnow-mcp --local my-data`. There is no account and no token,
  and the data stays on your machine.

The rest of this guide is about a team workspace. The local way
needs no sign-in at all.

## 2. Get the address and a token

Ask your admin for two things:

- The server address. It is your opensnow address with `/mcp` at
  the end.
- A token for your workspace.

A new token can read data but not change it. That is the right
token for most agent work. If you want the agent to create tables
or change rows, ask for a token with write access, and read
section 4 first so you know what that allows.

## 3. Add the server in your agent app

Agent apps differ, but the steps are the same shape:

1. Open the place in your app where its servers are listed, and add
   a new one.
2. For a workspace, enter the server address. Add the token as a
   header: name `Authorization`, value `Bearer` followed by a space
   and your token. Most apps have a field for headers like this.
3. For your own machine, set the command to `opensnow-mcp` and add
   `--local` and your folder name as its arguments.
4. Save, and ask the agent to list your tables.

If the agent lists your tables, the connection works. You see the
same tables in the web catalog.

![The web catalog showing the orders table and its columns](images/agent/02-catalog.png)

If the agent says it cannot connect, check the address ends with
`/mcp` and that the token is complete, then try again.

## 4. What the agent can do

With any token, the agent can:

- Find tables and columns, and look at a few sample rows.
- Run read queries and report the rows back to you.
- Read your team's shared metrics and terms, and use the metrics
  in its queries. A result names the metrics it used and whether
  each one is certified or still a draft, so the agent can tell
  you when a draft number is behind an answer.
- Read your dashboards and the charts on your worksheets.
- Check what its own queries cost.
- Search these help pages and the product docs to answer questions
  about how opensnow works. It searches only the docs that ship
  with opensnow, not the web.

With a write token, the agent can also create tables, add, change
and delete rows, and save charts and metrics. Reading and changing
are separate tools, and the token decides which ones work. An
agent with a read token that tries to change data is refused.

## 5. What it costs

Every query the agent runs is measured the same way as a query you
run yourself, and it carries its cost. Open **History** to see the
agent's runs next to yours, each with its cost.

![History with three runs, including the revenue query the agent ran, each with its cost](images/agent/01-history.png)

Your workspace limit applies to agent queries too. A query that
would pass the limit stops, and the run is recorded as stopped by
the limit.

## 6. Keep it safe

- There is no sign-in page for agents yet. The token is the key.
  Keep it out of chats, worksheets and files other people can read.
- If a token leaks, ask your admin to revoke it and give you a new
  one. The old token stops working.
- opensnow does not ask you to approve each change before the
  agent makes it. Some agent apps can ask you first. Turn that on
  in your app if you want a say before the agent changes data.
- Start with a read token. Ask for write access only when you have
  a job that needs it.

Last updated December 28, 2026

## Related articles

- [Connect your BI tool](connect-bi-tool.md)
- [Define a metric and get it certified](define-a-metric.md)
- [See what your queries cost](read-usage-and-costs.md)

# Your account and workspace settings

For anyone with an opensnow account who wants to know how they got it, what they can change, and who to ask when something stops working.

There is no settings page in opensnow today. Your admin sets your workspace up outside the product. This page covers what that means for you.

## 1. How you get an account

There is no sign-up page. Your admin creates your workspace and gives you one of these:

- A tenant name, a login and a password, or
- An API token.

The tenant name is the name of your workspace. You type it on the sign-in page, exactly as your admin gave it to you.

## 2. Sign in and sign out

1. Open your workspace address.
2. For password sign-in, enter the tenant name, your login and your password. Select **Sign in**.
3. For a token, select **Sign in with an API token instead**, paste the token and select **Sign in with token**.

![The sign-in card with tenant, login and password fields, and the link to sign in with an API token instead](images/account/01-sign-in.png)

Password sign-in gives you read and query access. Some actions, like creating a table, need a token with write access. Your admin can tell you which kind you have.

While you are signed in, the top bar shows your tenant name and your login. To leave, select **Sign out** at the top right.

Sessions expire. If opensnow says your session has ended, select **Sign in** and sign in the same way again. Your saved worksheets and history are still there.

## 3. If you cannot sign in

A failed sign-in shows one message and does not say which detail was wrong. Check the tenant name, login and password, then try again.

There is no reset link and no page where you can change your password. If you are locked out, ask your admin. Only your admin can set you up again.

## 4. What your admin controls

Your admin sets these up when your workspace is created, outside the product:

- The workspace limit on how much work queries can do. When your workspace reaches it, queries pause. See the next section.
- Who gets a login, and who gets a token with write access.

Your admin can choose your workspace size at setup or change it later. They pick how much memory your queries share and how many can run at once. If a big report keeps running out of memory, ask your admin about a larger size. A bigger workspace can run queries that return more rows, which cost more per query against your workspace limit. Changing the size keeps the same limit.

Your admin can also connect an AI provider for your workspace. That has its own guide, linked below. There is nothing for you to set up.

## 5. If your workspace reaches its limit

When a query passes the workspace limit, it stops and you see this message:

![A worksheet stopped by the workspace limit, with the message that queries are paused until an admin raises the cap](images/account/02-cost-cap.png)

Your data and worksheets are unchanged. Queries stay paused until an admin raises the limit. Ask your admin if you need it raised.

## 6. What you pay

Nothing inside the product. Every query shows what it cost to run, and History adds the runs up. That number is a measured cost, not an invoice. There is no bill page and no payment setting in opensnow. The guide linked below explains the numbers.

Last updated December 28, 2026

## Related articles

- [Sign in and run your first query](get-started.md)
- [See what your queries cost](read-usage-and-costs.md)
- [Turn on AI functions with your own provider](turn-on-ai-functions.md)

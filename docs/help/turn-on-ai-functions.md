# Turn on AI functions with your own provider

Use SQL to summarize support tickets, classify feedback or answer questions about text. You choose one model for your team. **Your AI account, your key, your bill.** opensnow shows how many calls each query made. You can also use a model server on your own machine.

AI starts off. In a hosted workspace, sign in with an **admin API token with write access**. Password sign-in lets you read the settings and run queries once AI is on.

## 1. Connect and test

1. Open **AI functions** and choose **Connect a provider**.
2. Give the connection a name your team will recognize in **History**.
3. Enter the **Endpoint** and **Model** from your provider. Use the base URL for an OpenAI-compatible chat service, without `/chat/completions`. For Ollama on the machine running opensnow, try `http://localhost:11434/v1` and the name of an installed model.
4. Paste your provider key into **Credential**. Leave it blank if your server needs no key. Keep keys out of SQL. Your team can see query text in History.
5. Optionally enter a **Monthly token cap**. Once the month's reported input and output tokens reach it, new AI queries stop. A query already running can take you over the cap. Blank leaves the monthly total uncapped.
6. Choose **Test connection**. This sends one short prompt on your account and saves nothing. Check the model and response time, then choose **Save connection**.

![The connection form after a successful test against a local model server](images/ai/03-connect.png)

## 2. Check what leaves, then switch AI on

Read the warning and check the destination. Turning on AI lets everyone who can run a query use this account.

- The value of each argument to the function, for each row the function is called on. For ai_summarize that is the text being summarized; for ai_extract it is the text and the question.
- For the four shaped functions (summarize, sentiment, classify, extract), one fixed instruction written by opensnow that wraps the argument. The instruction texts live in the code, are listed in docs, and change only with a release. ai_complete sends the prompt argument as written, with no wrapper.
- Nothing else. No schema, no table names, no other columns, no tenant name, no user identity. The provider sees the tenant's credential and the server's network address, the way any API caller is seen.

Select the switch beside **AI functions are off**. Check that it now says **AI functions are on**.

![The enabled switch, provider address, data warning and limits for the team](images/ai/04-enable.png)

## 3. Try five rows first

Choose **Back to AI functions** and **Open sample worksheet**. The example uses a table called `support_tickets` with `id`, `subject` and `body` columns. Replace those names with your own and use text you're allowed to send. Select **Run**.

```sql
SELECT id, subject, ai_summarize(body) AS summary
FROM (
  SELECT id, subject, body
  FROM support_tickets
  ORDER BY id LIMIT 5
) AS sample
ORDER BY id
```

**A final LIMIT alone does not bound provider calls.** The query shape does. A query that summarizes tickets before sorting them can send every ticket body even if it displays just five rows. Here the inner query sorts and selects five tickets first. The outer query sends only their bodies. A NULL argument gives a NULL result and makes no call.

![Five ticket summaries with the query cost and the AI line showing five calls, 240 input tokens and 60 output tokens](images/ai/05-worksheet.png)

Check the **AI** line below the results. It shows calls, provider, model and the token counts your provider reported. If it leaves counts out, they appear as unreported and cannot count toward the monthly cap. The dollar amount covers opensnow compute. Your provider bills you separately.

## 4. Pick a function and plan the next batch

- `ai_complete(prompt)` sends your words as written.
- `ai_summarize(text)` writes a short summary.
- `ai_sentiment(text)` returns a number from −1 to 1.
- `ai_classify(text, 'bug, feature, billing')` picks one of up to 20 comma-separated labels.
- `ai_extract(text, question)` answers the question from the text.

Filter by date or ID inside the sample first. An AI function in a filter can call your provider for every row it checks. Each dashboard refresh runs the query again.

A statement can use AI functions in up to eight places and make up to 100 calls, with 60 seconds of provider time. Each argument can have up to 24,000 characters. Each call times out after 15 seconds. opensnow never retries. If a query stops, you get no partial results. Check **History** for calls already made, then try a smaller batch.

## Change or disconnect the provider

Open **AI functions** and select **Edit connection**. You won't see the saved key again. Leave the field blank to keep it or enter a new key to replace it. If access fails, check the endpoint and model, replace a revoked key, test and save. A successful AI query clears the warning.

Select **Turn off AI** and use the switch to stop new AI queries while keeping the connection. **Delete** removes the connection and its key. Previous cost records stay in History.

In local mode, use the `set_ai_provider` tool with `name`, `base_url` and `model`. Include `credential` only if needed. Set `test_only` to true for a test, then omit it to save. Turn on AI with `{"enabled":true}` and run the sample with `query`. Read the record with `cost_records`.

Last updated December 28, 2026

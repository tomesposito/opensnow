"use strict";

const aiView = $("ai-view");
const aiPath = "/api/ai-provider";
const aiSample = `SELECT id, subject, ai_summarize(body) AS summary
FROM (
  SELECT id, subject, body
  FROM support_tickets
  ORDER BY id LIMIT 5
) AS sample
ORDER BY id`;
let aiRequest = 0;

function clearAi() {
  aiRequest++;
  aiView.replaceChildren();
  $("ai-message").replaceChildren();
}

$("dashboard-nav-ai").onclick = () => switchView("ai");

function aiAction(action) {
  return async event => {
    const request = ++aiRequest;
    const button = event?.currentTarget;
    if (button) button.disabled = true;
    $("ai-message").replaceChildren();
    try {
      const render = await action();
      if (request === aiRequest && sessionInfo) render();
    } catch (error) {
      if (request !== aiRequest || error.status === 401) return;
      $("ai-message").className = "alert red";
      $("ai-message").textContent = error.message;
    } finally {
      if (button) button.disabled = false;
    }
  };
}

const loadAi = aiAction(async () => {
  const state = await callApi("GET", aiPath);
  return () => aiOverview(state);
});

function aiWarning(provider) {
  return `<div class="panel amber ai-warning">
    <b>What leaves the warehouse when a query calls an AI function</b>
    <p>The value of each argument to the function, for each row the function is called on. For ai_summarize that is the text being summarized; for ai_extract it is the text and the question.</p>
    <p>For the four shaped functions (summarize, sentiment, classify, extract), one fixed instruction written by opensnow that wraps the argument. The instruction texts live in the code, are listed in docs, and change only with a release. ai_complete sends the prompt argument as written, with no wrapper.</p>
    <p>Nothing else. No schema, no table names, no other columns, no tenant name, no user identity. The provider sees the tenant's credential and the server's network address, the way any API caller is seen.</p>
    ${provider ? `<p>Calls go to <b>${esc(provider.base_url)}</b> on your account. Each statement’s cost record shows its calls.</p>` : ""}
  </div>`;
}

function aiCount(n) {
  return n == null ? "unreported" : n.toLocaleString();
}

function aiOverview(state) {
  clearAi();
  const {provider:p, month, functions} = state;
  const admin = sessionInfo.role === "admin" && sessionInfo.scopes.includes("write");
  const descriptions = {
    ai_complete:"Send a prompt as written",
    ai_summarize:"Write a short summary",
    ai_sentiment:"Score the text from −1 to 1",
    ai_classify:"Choose one of up to 20 comma-separated categories",
    ai_extract:"Answer a question from the text"
  };
  aiView.innerHTML = `<div class="toolbar"><h2>AI functions</h2><span class="spacer"></span>
    <button id="ai-agent" class="btn small">View in MCP</button></div>
    <p class="sub">Summarize, classify and answer questions about your data from SQL.</p>
    ${admin ? "" : '<p class="sub">To manage a provider, sign in with an admin token that has write access.</p>'}
    ${!p ? `<div class="empty">
      <h3>No AI provider connected</h3>
      <p>Connect your own AI account or a local model server. You choose the provider, supply the key and pay for the calls. AI stays off until an admin turns it on.</p>
      ${admin ? '<button class="btn primary" id="ai-edit">Connect a provider</button>' : ""}
      </div>${aiWarning()}` : `
    <div class="ai-block">
      <div class="toolbar">
        <span class="definition-icon" aria-hidden="true">✧</span>
        <div class="definition-description"><b>${esc(p.name)}</b><span class="sub">${esc(p.base_url)} · model ${esc(p.model)}</span></div>
        <span class="definition-status ${p.enabled ? "governed" : ""}">${p.enabled ? "On" : "Off"}</span>
        ${p.last_error ? '<span class="definition-status">Access failed</span>' : month.calls ? '<span class="definition-status governed">Working</span>' : ""}
      </div>
      ${p.last_error ? `<div class="panel red"><b>Access failed</b> · ${esc(p.last_error_at)}<p>${esc(p.last_error)}. Check the endpoint and credential, then test the connection. A successful query clears this warning.</p></div>` : ""}
      ${admin ? `<div class="toolbar">
        <button id="ai-edit" class="btn">Edit connection</button>
        <button id="ai-test" class="btn">Test connection</button>
        <span class="sub">One small call on your account</span><span class="spacer"></span>
        <button id="ai-settings" class="btn primary">${p.enabled ? "Turn off" : "Turn on"} AI</button>
        <button id="ai-delete" class="btn">Delete</button>
      </div><div id="ai-answer" role="status"></div>` : ""}
    </div>
    <div class="ai-block"><h3>This month</h3>
      ${aiCount(month.tokens)} reported tokens ${p.monthly_token_cap ? `of ${aiCount(p.monthly_token_cap)}
        <progress aria-label="Monthly tokens" value="${month.tokens}" max="${p.monthly_token_cap}"></progress>` : "· No monthly cap"}
      <p class="sub">${aiCount(month.calls)} calls across ${aiCount(month.statements)} statements. Counts include only tokens the provider reported.</p>
    </div>`}
    <div class="ai-block">
      <div class="toolbar"><h3>Functions</h3><span class="pill">${functions.length}</span><span class="spacer"></span>
      ${p?.enabled ? '<button id="ai-sample" class="btn small">Open sample worksheet</button>' : ""}</div>
      <table><tbody>${functions.map(f => `<tr><td>${esc(f.signature.split(" returns")[0])}</td><td>${esc(descriptions[f.name])}</td></tr>`).join("")}</tbody></table>
    </div>`;
  $("ai-agent").onclick = aiAgent;
  if ($("ai-sample")) $("ai-sample").onclick = () => {
    $("btn-ws-new").click();
    $("ws-name").value = "Ticket summaries";
    $("ws-sql").value = aiSample;
    switchView("worksheets");
  };
  if (!admin) return;
  $("ai-edit").onclick = () => aiForm(state);
  if (!p) return;
  $("ai-test").onclick = aiTest(() => ({}));
  $("ai-settings").onclick = () => aiSettings(state);
  $("ai-delete").onclick = aiAction(async () => {
    if (!confirm("Delete " + p.name + " and its credential? AI calls will stop. Query history will remain.")) return () => {};
    const updated = await callApi("POST", aiPath + "/delete", {});
    return () => aiOverview(updated);
  });
}

function aiTest(values) {
  return aiAction(async () => {
    const answer = $("ai-answer");
    const form = values();
    if (!form) return () => {};
    answer.className = "sub";
    answer.textContent = "Testing connection…";
    try {
      const result = await callApi("POST", aiPath + "/test", form);
      return () => {
        answer.className = "alert green";
        answer.textContent = "The provider answered" + (result.model ? " with model " + result.model : "") +
          " in " + result.elapsed_ms + " ms. Nothing was saved.";
      };
    } catch (error) {
      answer.replaceChildren();
      throw error;
    }
  });
}

function aiForm(state) {
  clearAi();
  const p = state.provider;
  aiView.innerHTML = `<div class="toolbar">
    <h2>${p ? "Edit connection" : "Connect an AI provider"}</h2>
    <span class="spacer"></span><button class="btn" id="ai-cancel">Cancel</button>
    <button class="btn primary" id="ai-save">Save connection</button>
    </div>
    <p class="sub">Use an OpenAI-compatible chat endpoint, including gateways and local model servers.</p>
    <form class="ai-fields" id="ai-form" autocomplete="off">
      <label for="ai-name">Name</label><input class="input" id="ai-name" required placeholder="Company AI">
      <label for="ai-url">Endpoint</label>
      <div><input class="input" id="ai-url" type="url" required placeholder="https://api.openai.com/v1">
        <p class="sub">For Ollama on this machine, use http://localhost:11434/v1. Include the API version in the base URL.</p></div>
      <label for="ai-model">Model</label><input class="input" id="ai-model" required placeholder="Model name from your provider">
      <label for="ai-key">Credential</label>
      <div><input class="input" type="password" id="ai-key" autocomplete="new-password">
        <p class="sub">Write-only. You won’t see the key again after saving. Leave blank for a local server that needs no key. On edit, blank keeps the saved key.</p>
        <div class="alert amber hidden" id="ai-key-warning">This endpoint is remote. Most remote providers require a credential.</div>
      </div>
      <label for="ai-cap">Monthly token cap</label>
      <div><input class="input" id="ai-cap" type="number" min="1" step="1" max="9007199254740991" placeholder="Optional">
        <p class="sub">Once reported tokens reach the cap, new AI queries stop until next month. Leave blank to use only the per-statement limits.</p></div>
      <label for="ai-test">Test</label>
      <div><button class="btn" type="button" id="ai-test">Test connection</button>
        <p class="sub">Makes one tiny call on your account and saves nothing.</p><div id="ai-answer" role="status"></div></div>
    </form>
    <div class="panel amber"><b>The bill is yours.</b> Your provider charges your account. opensnow records calls and reported tokens on each statement’s cost record.</div>`;
  const form = $("ai-form");
  $("ai-name").value = p?.name || "";
  $("ai-url").value = p?.base_url || "";
  $("ai-model").value = p?.model || "";
  $("ai-cap").value = p?.monthly_token_cap ?? "";
  form.oninput = () => {
    $("ai-answer").replaceChildren();
    $("ai-answer").className = "";
    let host;
    try { host = new URL($("ai-url").value).hostname; } catch (_) {}
    const local = !host || ["localhost", "[::1]"].includes(host) || host.startsWith("127.");
    $("ai-key-warning").classList.toggle("hidden", local || Boolean($("ai-key").value) || !!p);
  };
  const values = () => form.reportValidity() && {
    name:$("ai-name").value, base_url:$("ai-url").value, model:$("ai-model").value,
    credential:$("ai-key").value, monthly_token_cap:$("ai-cap").value ? $("ai-cap").valueAsNumber : null
  };
  $("ai-cancel").onclick = () => aiOverview(state);
  $("ai-test").onclick = aiTest(values);
  $("ai-save").onclick = aiAction(async () => {
    const data = values();
    if (!data) return () => {};
    const updated = await callApi("POST", aiPath, data);
    return () => aiSettings(updated);
  });
  form.onsubmit = event => { event.preventDefault(); $("ai-save").click(); };
}

function aiSettings(state) {
  clearAi();
  const p = state.provider;
  aiView.innerHTML = `<div class="toolbar"><h2>AI for this tenant</h2><span class="spacer"></span>
    <button class="btn" id="ai-back">Back to AI functions</button></div>
    <p class="sub">An admin controls access for everyone in ${esc(sessionInfo.tenant_name)}.</p>
    <div class="ai-block toolbar">
      <button class="ai-switch" role="switch" id="ai-switch" aria-label="Enable AI functions" aria-checked="${p.enabled}"></button>
      <div class="definition-description"><b>AI functions are ${p.enabled ? "on" : "off"}</b>
        <div class="sub">When on, any query can call the five functions using ${esc(p.name)}. Turning AI off stops new calls and keeps the connection saved. Other queries keep working.</div>
      </div>
    </div>
    ${aiWarning(p)}
    <div class="ai-block"><h3>Limits</h3><table>
      <tr><td>Per statement</td><td>100 calls, 60 seconds of provider time and up to 8 uses of AI functions in the SQL text</td></tr>
      <tr><td>Per call</td><td>15 seconds, 24,000 characters per argument and no retries</td></tr>
      <tr><td>Per month</td><td>${p.monthly_token_cap ? aiCount(p.monthly_token_cap) + " tokens" : "No cap set"}</td></tr>
    </table></div>`;
  $("ai-back").onclick = () => aiOverview(state);
  $("ai-switch").onclick = aiAction(async () => {
    const updated = await callApi("POST", aiPath, {enabled:!p.enabled});
    return () => { aiSettings(updated); $("ai-switch").focus(); };
  });
}

function aiLine(usage, advice = false) {
  if (!usage) return "";
  return `<div class="ai-line"><b>AI</b>${aiCount(usage.calls)} ${usage.calls === 1 ? "call" : "calls"} · ${esc(usage.provider)} · ${esc(usage.model)} · ${aiCount(usage.prompt_tokens)} tokens in, ${aiCount(usage.completion_tokens)} out · billed to your provider account</div>` +
    (advice ? '<p class="sub">Before you scale up, filter and sample in a subquery. A final LIMIT alone does not bound provider calls.</p>' : "");
}

function showAiError(err, note) {
  const usage = err.data?.cost_record?.ai_usage;
  if (!usage && !/\bAI\b|ai_(sentiment|classify)/i.test(err.message)) return false;
  const limit = /AI limit/.test(err.message);
  const panel = $(limit ? "panel-cap" : "panel-error");
  const reason = err.message.replace(/^(invalid input: |engine error: |Execution error: )+/i, "");
  let advice = "";
  if (limit) advice = "No results were returned. Use a smaller batch or filter in a subquery before calling AI.";
  if (/not set up|turned off/i.test(reason)) advice = "Nothing was sent. A tenant admin can connect a provider, test it and turn on AI functions.";
  if (/rejected the credential/.test(reason)) advice = "Ask an admin to update the credential and test the connection.";
  panel.classList.remove("hidden");
  panel.innerHTML = `<b>${limit ? "Stopped" : "Query failed"}</b> · ${esc(reason)}<p>${esc(advice)}</p>${esc(note)}${aiLine(usage)}
    <div class="toolbar"><button id="ai-go" class="btn small">Go to AI functions</button></div>`;
  $("ai-go").onclick = () => switchView("ai");
  return true;
}

const aiAgent = aiAction(async () => {
  async function tool(id, name, args) {
    const reply = await callApi("POST", "/mcp", {
      jsonrpc:"2.0", id, method:"tools/call", params:{name, arguments:args}
    });
    const text = reply.result.content[0].text;
    if (reply.result.isError) {
      if (text === "authentication failed") sessionEnded();
      throw new Error(text);
    }
    return JSON.parse(text);
  }
  const list = await tool(1, "list_ai_functions", {});
  return () => {
    clearAi();
    aiView.innerHTML = `<div class="toolbar"><h2>Agent view over MCP</h2><span class="spacer"></span>
      <button class="btn" id="ai-back">Back to AI functions</button></div>
      <h3>list_ai_functions</h3><pre class="definition-mcp" id="ai-tools"></pre>
      <h3>query</h3><pre class="definition-code">${esc(aiSample)}</pre>
      <div class="toolbar"><button id="ai-run" class="btn primary">Run</button>
      <span class="sub">Sends up to five ticket bodies to your provider. Each run is metered.</span></div>
      <div id="ai-tool-reply"></div>`;
    $("ai-back").onclick = loadAi;
    $("ai-tools").textContent = JSON.stringify(list, null, 2);
    $("ai-run").onclick = aiAction(async () => {
      $("ai-tool-reply").replaceChildren();
      const result = await tool(2, "query", {sql:aiSample});
      return () => {
        const pre = document.createElement("pre");
        pre.className = "definition-mcp";
        pre.textContent = JSON.stringify(result, null, 2);
        $("ai-tool-reply").replaceChildren(pre);
      };
    });
  };
});

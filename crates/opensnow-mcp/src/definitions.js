"use strict";

// These screens use the same authenticated API and session teardown as worksheets.
const definitionView = $("definition-view");
let definitionRequest = 0;
const definitionTemplate = `name: net_revenue
kind: metric
meaning: Money kept from orders after refunds.
sql:
  SELECT region, SUM(amount) AS net_revenue
  FROM orders
  WHERE status <> 'refunded'
  GROUP BY region`;

function definitionBadge(status) {
  return status === "governed"
    ? '<span class="definition-status governed">Governed</span>'
    : '<span class="definition-status">Draft</span>';
}

function definitionStamp(d) {
  const date = new Date(d.certified_at || d.updated_at).toLocaleDateString(undefined, {
    month: "short", day: "numeric", year: "numeric"
  });
  return d.certified_at ? "Certified by " + d.certified_by + " · " + date : "Updated " + date;
}

function exactDollars(amount) {
  return "$" + Number(amount).toLocaleString("en-US", {
    maximumSignificantDigits: 17, useGrouping: false
  });
}

function clearDefinitions() {
  definitionRequest++;
  for (const id of ["definition-view", "definition-error", "run-definitions", "draft-warning"]) {
    $(id).replaceChildren();
  }
  $("definition-error").classList.add("hidden");
}

function definitionAction(action) {
  return async event => {
    const request = ++definitionRequest;
    const button = event?.currentTarget;
    if (button) button.disabled = true;
    $("definition-error").classList.add("hidden");
    try {
      const render = await action();
      if (request === definitionRequest && sessionInfo) render();
    } catch (error) {
      if (request !== definitionRequest || error.status === 401) return;
      $("definition-error").textContent = error.message;
      $("definition-error").classList.remove("hidden");
    } finally {
      if (button) button.disabled = false;
    }
  };
}

$("dashboard-nav-definitions").onclick = () => switchView("definitions");
const loadDefinitions = definitionAction(async () => {
  const { definitions } = await callApi("GET", "/api/definitions");
  return () => showDefinitionList(definitions);
});

function showDefinitionList(list) {
  const writable = sessionInfo.scopes.includes("write");
  const governed = list.filter(d => d.status === "governed").length;
  const create = '<button class="btn primary" id="definition-new">New definition</button>';
  definitionView.innerHTML = `
    <div class="toolbar">
      <h2>Definitions</h2><span class="spacer"></span>
      ${list.length ? '<button class="btn" id="definition-export">Export</button>' : ""}
      ${writable && list.length ? create : ""}
    </div>
    <p class="sub">${list.length
      ? list.length + " " + (list.length === 1 ? "definition" : "definitions") + " · " + governed + " governed · " + (list.length - governed) + " draft · Shared with the whole tenant"
      : "Define a number once. Every agent and worksheet uses the same definition."}</p>
    ${writable ? "" : '<p class="sub">Read only. Sign in with a write token to add or edit definitions.</p>'}
    ${list.length ? list.map(d => `
      <button class="definition-row">
        <span class="definition-icon" aria-hidden="true">${d.kind === "metric" ? "∑" : "¶"}</span>
        <span class="definition-description">
          <span><b>${esc(d.name)}</b> <span class="pill">${esc(d.kind)}</span> · v${d.version}</span>
          <span class="sub">${esc(d.meaning)}</span>
        </span>
        ${definitionBadge(d.status)}
        <span class="sub definition-stamp">${esc(definitionStamp(d))}</span>
      </button>`).join("") : `
      <div class="empty">
        <h3>No definitions yet</h3>
        <p>Start with a number people ask for, like net revenue. Give it a meaning and a query.<br>
        Save a draft for everyone to try, then ask an admin to certify it.</p>
        ${writable ? create : ""}
      </div>`}
  `;
  if (writable) $("definition-new").onclick = () => editDefinition(null);
  if (list.length) $("definition-export").onclick = exportDefinitions;
  definitionView.querySelectorAll(".definition-row").forEach((row, i) => {
    row.onclick = openDefinition(list[i].name);
  });
}

function openDefinition(name) {
  return definitionAction(async () => {
    const key = name === "export" ? "%65xport" : encodeURIComponent(name);
    const d = await callApi("GET", "/api/definitions/" + key);
    return () => editDefinition(d);
  });
}

function definitionPage(content) {
  $("definition-error").classList.add("hidden");
  definitionView.innerHTML = '<button class="btn small definition-back" id="definition-back">← Definitions</button>' + content;
  $("definition-back").onclick = loadDefinitions;
}

function editDefinition(d) {
  const writable = sessionInfo.scopes.includes("write");
  const admin = writable && sessionInfo.role === "admin";
  const governed = d?.status === "governed";
  const version = (d?.version || 0) + 1;
  definitionPage(`
    <div class="toolbar">
      <h2>${d ? esc(d.name) + " " + definitionBadge(d.status) : "New definition"}</h2>
      <span class="spacer"></span>
      ${d ? '<button class="btn" id="definition-agent">View in MCP</button>' : ""}
      ${d && admin ? '<button class="btn" id="definition-certify">' + (governed ? "Remove certification" : "Certify") + '</button>' : ""}
      ${d && writable && (admin || !governed) ? '<button class="btn" id="definition-delete">Delete</button>' : ""}
      ${writable ? '<button class="btn primary" id="definition-save">' + (d ? "Save" : "Save draft") + '</button>' : ""}
    </div>
    <p class="sub">${d
      ? esc(d.kind) + " · Version " + d.version + " · " + esc(definitionStamp(d)) + " · Created by " + esc(d.created_by)
      : "Saves as a draft. An admin can certify it after review."}</p>
    <div class="definition-split">
      <div>
        <label for="definition-text">Definition text</label>
        <textarea class="sql" id="definition-text" spellcheck="false" ${writable ? "" : "readonly"}></textarea>
      </div>
      <div>
        <label for="definition-preview">Parsed fields</label>
        <pre class="definition-code" id="definition-preview"></pre>
        <p class="sub">Use a term for a meaning alone. A metric also needs one read-only SELECT. Use table names without a namespace. The server checks SQL when you save.</p>
      </div>
    </div>
    ${!writable ? '<p class="sub">Read only. Sign in with a write token to edit.</p>' : governed
      ? `<div class="panel amber"><b>Saving an edit makes this a draft again.</b> Version ${version} will need a new certification. Previous runs keep the version they used in their cost records.</div>`
      : '<div class="panel amber"><b>Not certified yet.</b> Agents and worksheets can use a saved draft right away. Results will show its draft status.</div>'}
  `);
  const text = $("definition-text");
  text.value = d?.definition_text ?? definitionTemplate;
  const preview = () => {
    const lines = text.value.trim().split(/\r?\n/);
    const field = (index, prefix) => lines[index]?.startsWith(prefix) ? lines[index].slice(prefix.length).trim() : "";
    const sql = lines.findIndex(line => line.trimEnd() === "sql:");
    const meaning = [field(2, "meaning:"), ...lines.slice(3, sql < 0 ? undefined : sql)].join(" ").trim();
    const fields = [
      ["name", field(0, "name:")], ["kind", field(1, "kind:")], ["meaning", meaning],
      ["sql", sql >= 0 ? lines.slice(sql + 1).join("\n").trim() ? "Present" : "Empty" : "None"],
      ["status", writable ? "Draft on save · version " + version : d.status + " · version " + d.version],
    ];
    $("definition-preview").innerHTML = fields.map(([label, value]) => "<b>" + label + "</b>  " + esc(value || "Missing")).join("\n");
    // Certification applies to the stored text, never to unsaved edits.
    if ($("definition-certify")) $("definition-certify").disabled = text.value !== d.definition_text.replace(/\r\n/g, "\n");
  };
  text.oninput = preview;
  preview();
  if (writable) $("definition-save").onclick = definitionAction(async () => {
    const saved = await callApi("POST", "/api/definitions", { id: d?.id, definition_text: text.value });
    return () => editDefinition(saved);
  });
  if (d && admin) $("definition-certify").onclick = definitionAction(async () => {
    const saved = await callApi("POST", "/api/definitions/certify", {
      name: d.name, status: governed ? "draft" : "governed"
    });
    return () => editDefinition(saved);
  });
  if ($("definition-delete")) $("definition-delete").onclick = definitionAction(async () => {
    if (!confirm("Delete " + d.name + " for everyone in the tenant?")) return () => {};
    await callApi("POST", "/api/definitions/delete", { name: d.name });
    return loadDefinitions;
  });
  if (d) $("definition-agent").onclick = agentView(d.name);
}

const exportDefinitions = definitionAction(async () => {
  const bundle = await callApi("GET", "/api/definitions/export");
  return () => {
    definitionPage(`
      <div class="toolbar">
        <h2>Export definitions</h2><span class="spacer"></span>
        <button class="btn" id="definition-copy">Copy</button>
        <button class="btn primary" id="definition-download">Download .txt</button>
      </div>
      <p class="sub">Plain text with the current version and certification of each definition.</p>
      <pre id="definition-bundle" class="definition-code"></pre>`);
    $("definition-bundle").textContent = bundle;
    $("definition-copy").onclick = definitionAction(async () => {
      await navigator.clipboard.writeText(bundle);
      return () => { $("definition-copy").textContent = "Copied"; };
    });
    $("definition-download").onclick = () => {
      const link = document.createElement("a");
      link.href = URL.createObjectURL(new Blob([bundle], {type:"text/plain;charset=utf-8"}));
      link.download = "opensnow-definitions.txt";
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 1000);
    };
  };
});

function showRunDefinitions(result) {
  const definitions = result.definitions || [];
  const drafts = result.definitions_used.filter(d => d.status === "draft");
  $("result-layout").classList.toggle("with-definitions", definitions.length > 0);
  $("draft-warning").classList.toggle("hidden", !drafts.length);
  $("draft-warning").innerHTML = drafts.length
    ? "<b>This run used " + (drafts.length === 1 ? "a draft definition." : "draft definitions.") + "</b> " +
      drafts.map(d => esc(d.name) + " (version " + d.version + ")").join(", ") +
      " · These numbers may change after review."
    : "";
  $("run-definitions").innerHTML = definitions.map(d => `
    <div class="definition-panel definition-snapshot">
      <div class="toolbar"><h3>Definition used</h3><span class="spacer"></span>${definitionBadge(d.status)}</div>
      <p><b>${esc(d.name)}</b> · Version ${d.version}</p>
      <p class="sub">${esc(definitionStamp(d))}</p>
      <p>${esc(d.meaning)}</p>
      <pre class="definition-code">${esc(d.sql_text)}</pre>
      <button class="btn small">Open definition</button>
    </div>`).join("");
  $("run-definitions").querySelectorAll("button").forEach((button, i) => {
    button.onclick = () => {
      switchView("definitions");
      openDefinition(definitions[i].name)();
    };
  });
}

// Show the actual tool responses an agent receives using this session.
// Discovery is free. Only an explicit Run action submits a metered query.
function agentView(name) {
  async function tool(id, toolName, args) {
    const response = await callApi("POST", "/mcp", {
      jsonrpc: "2.0", id, method: "tools/call", params: { name: toolName, arguments: args }
    });
    const text = response.result.content[0].text;
    if (response.result.isError) {
      if (text === "authentication failed") sessionEnded();
      throw new Error(text);
    }
    return JSON.parse(text);
  }
  return definitionAction(async () => {
    const list = await tool(1, "list_definitions", {});
    const d = await tool(2, "get_definition", { name });
    return () => {
      const sql = "SELECT * FROM metrics." + d.name + " LIMIT 10";
      definitionPage(`
        <div class="toolbar"><h2>Agent view over MCP</h2><span class="spacer"></span>${definitionBadge(d.status)}</div>
        <p class="sub">Live responses from the tools available to this session.</p>
        <div class="definition-split">
          <div><b>list_definitions {}</b><pre class="definition-mcp" id="mcp-list"></pre></div>
          <div><b>get_definition {"name": "${esc(name)}"}</b><pre class="definition-mcp" id="mcp-get"></pre></div>
        </div>
        ${d.kind === "metric" ? `
          <div class="toolbar">
            <b>query</b><code>${esc(sql)}</code><span class="spacer"></span>
            <span class="sub">One metered query</span><button class="btn primary" id="mcp-run">Run</button>
          </div>
          <div id="mcp-response"></div>` : ""}
      `);
      $("mcp-list").textContent = list.map(item => JSON.stringify(item)).join("\n");
      $("mcp-get").textContent = JSON.stringify(d, null, 2);
      if (d.kind === "metric") $("mcp-run").onclick = definitionAction(async () => {
        $("mcp-response").replaceChildren();
        const result = await tool(3, "query", {sql});
        return () => {
          const drafts = result.definitions_used.filter(ref => ref.status === "draft");
          $("mcp-response").innerHTML = (drafts.length
            ? '<p class="panel amber">Draft definition used · ' + esc(drafts.map(ref => ref.name).join(", ")) + '</p>' : "")
            + '<pre class="definition-mcp"></pre>';
          $("mcp-response").querySelector("pre").textContent = "{\n  " + Object.entries(result)
            .map(([key, value]) => JSON.stringify(key) + ": " + JSON.stringify(value)).join(",\n  ") + "\n}";
        };
      });
    };
  });
}

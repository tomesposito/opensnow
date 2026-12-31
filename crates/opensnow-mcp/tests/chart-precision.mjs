import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

// Load the browser script and inspect exactly what drawChart sends to Vega.
let plotted;
let finalized = 0;
const browser = {
  structuredClone, token: "", $: () => ({}),
  document: { createElement: () => ({}) },
  vegaEmbed: async (_, spec) => {
    plotted = spec;
    return { finalize() { finalized++; } };
  },
};
runInNewContext(readFileSync(new URL("../src/analytics.js", import.meta.url), "utf8"), browser);
const container = {
  children: [],
  append(child) { this.children.push(child); },
  replaceChildren() { this.children = []; },
};
const columns = [
  { name: "id", type: "Int64" },
  { name: "amount", type: "Decimal128(38, 18)" },
  { name: "day", type: "Date32" },
];
const ids = ["9007199254740995", "9007199254740996"];
const decimal = "123.450000000000000001";
const group = { field: "id", type: "nominal" };
const spec = { mark: "bar", encoding: {
  x: { field: "day" }, y: { field: "amount", type: "quantitative" },
  color: group, xOffset: group,
} };
function values(channel) {
  return Array.from(plotted.data.values, row => row[plotted.encoding[channel].field]);
}

await browser.drawChart(container, spec, { columns, rows: [
  [ids[0], "200", "2026-12-31"], [ids[1], "123.45", null], [null, null, null],
] });
assert.deepEqual(values("color"), [...ids, null]);
assert.deepEqual(values("xOffset"), [...ids, null]);
assert.deepEqual(values("x"), ["2026-12-31", null, null]);
assert.deepEqual(values("y"), [200, 123.45, null]);
assert.equal(container.children.length, 1);
assert.equal(group.field, "id");

const rows = [[ids[0], decimal, null], [null, null, null]];
const x = { field: "amount", type: "ordinal" };
const y = { field: "id", type: "ordinal" };
await browser.drawChart(container, { mark: "rect", encoding: { x, y } }, { columns, rows });
assert.deepEqual(values("x"), [decimal, null]);
assert.deepEqual(values("y"), [ids[0], null]);
assert.equal(container.children.length, 1);

await browser.drawChart(container, { mark: "point", encoding: {
  x, y: { field: "amount" },
} }, { columns, rows });
assert.notEqual(plotted.encoding.x.field, plotted.encoding.y.field);
assert.deepEqual(values("x"), [decimal, null]);
assert.deepEqual(values("y"), [123.45, null]);
assert.match(container.children[1].textContent, /reduced precision.*results table.*exact/);
browser.clearChart(container);
assert.equal(container.children.length, 0);
assert.equal(finalized, 3);

for (const amount of ["200", "123.45", "9007199254740991", "-1.2300E+2", "0.0000001200",
                      "1.2e-7", "-0.00", "inf", "-inf", "NaN"]) {
  await browser.drawChart(container, spec, { columns, rows: [[null, amount, null]] });
  assert.equal(container.children.length, 1, amount);
  assert.equal(values("y")[0], Number(amount));
}
for (const amount of ["9007199254740992", "-9007199254740993", "1.00000000000000001e3", "1e-500", "1e500"]) {
  await browser.drawChart(container, spec, { columns, rows: [[null, amount, null]] });
  assert.equal(container.children.length, 2, amount);
}

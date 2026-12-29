import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const { Client } = require(process.env.OPENSNOW_PG_MODULE || 'pg');
const connectionString = process.env.OPENSNOW_PG_URL;
assert.ok(connectionString, 'Set OPENSNOW_PG_URL to an opensnow PostgreSQL connection string');

const client = new Client({ connectionString });
await client.connect();
try {
  await client.query("SET TIME ZONE 'UTC'");
  console.log('PASS stock pg login and UTC session setup');

  const tables = await client.query(
    'SELECT table_schema, table_name FROM information_schema.tables ORDER BY table_schema, table_name',
  );
  assert.ok(tables.rows.some(({ table_name }) => table_name === 'facts'), 'Expected the facts fixture');
  console.log('PASS stock pg table discovery');

  const result = await client.query({
    text: `WITH "__opensight_filtered" AS (SELECT * FROM "facts" WHERE "dept" = $1)
      SELECT "amount" AS "amount" FROM "__opensight_filtered" ORDER BY "amount"`,
    values: ['1'],
    rowMode: 'array',
    types: { getTypeParser: () => (value) => value },
  });
  assert.deepEqual(result.rows, [['10'], ['30']]);
  assert.equal(result.rowCount, 2);
  console.log('PASS stock pg parameterized query and exact result rows');

  // A parameter bound for a text comparison keeps its exact characters,
  // and a numeric-looking parameter still matches a numeric column.
  const byName = await client.query({
    text: 'SELECT "id" FROM "departments" WHERE "name" = $1',
    values: ['Engine;ering'],
    rowMode: 'array',
    types: { getTypeParser: () => (value) => value },
  });
  assert.deepEqual(byName.rows, [['1']]);
  const byId = await client.query({
    text: 'SELECT "name" FROM "departments" WHERE "id" = $1',
    values: ['2'],
    rowMode: 'array',
    types: { getTypeParser: () => (value) => value },
  });
  assert.deepEqual(byId.rows, [['Sales']]);
  console.log('PASS stock pg text and numeric parameter round trips');

  // The original bug: identifiers with leading zeros or a leading plus,
  // bound to a text column, must be stored and found exactly as sent.
  await client.query('CREATE TABLE codes (code VARCHAR, dept BIGINT)');
  await client.query({
    text: 'INSERT INTO codes VALUES ($1, $2)',
    values: ['00123', '1'],
  });
  await client.query({
    text: 'INSERT INTO codes VALUES ($1, $2)',
    values: ['+00123', '2'],
  });
  for (const [value, dept] of [['00123', '1'], ['+00123', '2'], ['123', null]]) {
    const found = await client.query({
      text: 'SELECT "dept" FROM "codes" WHERE "code" = $1',
      values: [value],
      rowMode: 'array',
      types: { getTypeParser: () => (v) => v },
    });
    assert.deepEqual(found.rows, dept === null ? [] : [[dept]]);
  }
  console.log('PASS stock pg leading-zero and signed identifiers round trip exactly');
} finally {
  await client.end();
}

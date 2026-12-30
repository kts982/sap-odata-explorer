#!/usr/bin/env node
// Comparing the answers of two users (tauri-app/src/compare.js): which rows
// belong together, what differs, and above all what is claimed about a row
// that only one of the users has. "BIZ_USER does not get this row" must
// never be said because the row was merely on another page.
//
// Run locally:
//   node scripts/test-compare.mjs
// Exits 0 on pass, 1 on any assertion failure.

import assert from 'node:assert/strict';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const {
  answerIsComplete, compareRows, comparisonColumns, comparisonRecords, countByStatus, differingFields,
  differingMembers, isOpen, judgeByKey, keyFilterParams, keyFilters, rowIdentity, sameError, sameValue, statusText,
} = await import(pathToFileURL(resolve(HERE, '..', 'tauri-app', 'src', 'compare.js')).href);

const tests = [];
const test = (name, fn) => tests.push({ name, fn });

const order = (id, more = {}) => ({ ID: id, Status: 'O', ...more });
const orders = (...ids) => ids.map(id => order(id));
const COMPLETE = { a: true, b: true };
const PAGES = { a: false, b: false };
// `O1=` same, `O1!` different, `O1<` only a, `O1>` only b; `?` = not known.
const outline = result => result.rows.map(r =>
  (r.a || r.b).ID + ({ same: '=', different: '!', a: '<', b: '>' })[r.status] + (isOpen(r) ? '?' : '')).join(' ');

// ── Values ──

test('values: bookkeeping is no difference, at any depth', () => {
  assert.ok(sameValue(
    { ID: '1', '@odata.etag': 'W/"1"', _Items: [{ Pos: 1, '@odata.etag': 'W/"a"' }] },
    { ID: '1', '@odata.etag': 'W/"2"', _Items: [{ Pos: 1, '@odata.etag': 'W/"b"' }] },
  ));
  assert.deepEqual(differingFields(
    { ID: '1', __metadata: { etag: 'x' }, to_Items: { __deferred: { uri: 'x' } } },
    { ID: '1', __metadata: { etag: 'y' }, to_Items: { __deferred: { uri: 'y' } } },
  ), []);
});

test('values: types, null, missing fields and array order count', () => {
  assert.ok(!sameValue(1, '1'));
  assert.ok(!sameValue(null, ''));
  assert.ok(!sameValue([1, 2], [2, 1]));
  assert.ok(!sameValue([], {}));
  assert.deepEqual(differingFields({ ID: '1', Price: null }, { ID: '1' }), ['Price']);
  assert.deepEqual(differingFields({ ID: '1' }, { ID: '1', Price: 5 }), ['Price']);
});

test('values: a difference deep in an expanded entity is found', () => {
  const row = price => ({ ID: '1', _Items: [{ Pos: 1, _Product: { Name: 'x', Price: price } }] });
  assert.deepEqual(differingFields(row(1), row(2)), ['_Items']);
});

test('values: the members that differ inside a control field', () => {
  assert.deepEqual(
    differingMembers({ Edit: true, accept: true, Sub: { x: 1, y: 1 } }, { Edit: false, accept: true, Sub: { x: 1, y: 2 } }),
    [['Edit', true, false], ['Sub/y', 1, 2]],
  );
  assert.deepEqual(differingMembers(undefined, { Edit: true }), [['', undefined, { Edit: true }]]);
});

// ── Identity ──

test('identity: by the key, also a composite one with null and numbers', () => {
  const id = rowIdentity([{ A: 1, B: null, C: 'x' }, { A: 1, B: 2, C: 'y' }], ['A', 'B']);
  assert.equal(id.kind, 'key');
  assert.notEqual(id.of({ A: 1, B: null }), id.of({ A: 1, B: 2 }));
  assert.notEqual(id.of({ A: 1, B: 2 }), id.of({ A: '1', B: 2 }));
});

test('identity: V2 rows without their key columns are matched by address', () => {
  const row = (id, price) => ({ Price: price, __metadata: { id: `http://h/S/P('${id}')` } });
  const result = compareRows([row('A', '1'), row('B', '2')], [row('B', '3')], ['ID'], COMPLETE);
  assert.equal(result.matchedBy, 'id');
  assert.deepEqual(result.rows.map(r => r.status), ['a', 'different']);
});

test('identity: rows that cannot be matched are not compared', () => {
  assert.equal(compareRows([{ Price: 1 }], [{ Price: 1 }], ['ID'], COMPLETE), null);
  assert.equal(compareRows([{ Price: 1 }], [{ Price: 1 }], [], COMPLETE), null);
});

test('identity: rows of one side only need no match', () => {
  const result = compareRows([{ Price: 1 }, { Price: 2 }], [], ['ID'], COMPLETE);
  assert.deepEqual(result.rows.map(r => [r.status, r.verdict]), [['a', 'missing'], ['a', 'missing']]);
});

test('identity: rows that repeat a key are matched in order and reported', () => {
  const result = compareRows(
    [order('1', { Pos: 1 }), order('1', { Pos: 2 }), order('2')],
    [order('1', { Pos: 1 }), order('1', { Pos: 3 }), order('1', { Pos: 4 })],
    ['ID'], COMPLETE,
  );
  assert.equal(outline(result), '1= 1! 2< 1>');
  assert.equal(result.repeated, 3);
});

// ── Matching ──

test('matching: keeps the order of the first user and slots in the rows of the second', () => {
  const result = compareRows(orders('2', '3', '5'), orders('1', '2', '4', '5', '6'), ['ID'], COMPLETE);
  assert.equal(outline(result), '1> 2= 3< 4> 5= 6>');
  assert.deepEqual(countByStatus(result.rows), { all: 6, same: 2, different: 0, a: 1, b: 3, open: 0 });
});

test('matching: the same rows in another order are the same rows', () => {
  assert.equal(outline(compareRows(orders('1', '2', '3'), orders('3', '1', '2'), ['ID'], COMPLETE)), '1= 2= 3=');
});

test('matching: names the fields that differ', () => {
  const result = compareRows([order('1', { Price: 5, City: 'X' })], [order('1', { Price: null, City: 'X' })], ['ID'], COMPLETE);
  assert.deepEqual(result.rows[0].fields, ['Price']);
});

test('pages: a row missing from the other page is no verdict', () => {
  // $top=4 for both; the second user may read every second order.
  const result = compareRows(orders('1', '2', '3', '4'), orders('2', '4', '6', '8'), ['ID'], PAGES);
  assert.equal(outline(result), '1<? 2= 3<? 4= 6>? 8>?');
  assert.equal(countByStatus(result.rows).open, 4);
});

test('pages: a complete answer of the one user settles the rows of the other', () => {
  const result = compareRows(orders('1', '2', '3'), orders('2', '9'), ['ID'], { a: false, b: true });
  assert.equal(outline(result), '1< 2= 3< 9>?');
});

test('complete: only with the total, or an empty answer', () => {
  const v4 = (rows, total, more = {}) => ({ value: rows, ...(total === undefined ? {} : { '@odata.count': total }), ...more });
  assert.ok(answerIsComplete(v4([1, 2], 2), { top: 20 }, 2));
  assert.ok(!answerIsComplete(v4([1, 2], 3), { top: 2 }, 2));
  // Fewer rows than $top may be the server's own limit.
  assert.ok(!answerIsComplete(v4([1, 2]), { top: 20 }, 2));
  assert.ok(answerIsComplete(v4([]), { top: 20 }, 0));
  assert.ok(!answerIsComplete(v4([]), { top: 0 }, 0));
  assert.ok(!answerIsComplete(v4([], 5), { top: 0 }, 0));
  assert.ok(answerIsComplete(v4([], 0), { top: 0 }, 0));
  // Past the first page, or with more to come.
  assert.ok(!answerIsComplete(v4([], 40), { top: 20, skip: 60 }, 0));
  assert.ok(!answerIsComplete(v4([1], 1, { '@odata.nextLink': 'S?$skiptoken=1' }), { top: 20 }, 1));
  assert.ok(!answerIsComplete(v4([1], 1), { skiptoken: '20' }, 1));
  assert.ok(answerIsComplete({ d: { results: [1], __count: '1' } }, { top: 20 }, 1));
  assert.ok(answerIsComplete({ '@odata.context': 'x' }, { key: "'1'" }, 1));
});

// ── Asking for single rows ──

const TYPES = { ID: 'Edm.String', UUID: 'Edm.Guid', Active: 'Edm.Boolean' };
const onlyA = (...ids) => compareRows(orders(...ids), [], ['ID'], PAGES).rows;

test('key filter: one row, a composite key, both versions', () => {
  const row = { a: { UUID: '0005', Active: true }, b: null, status: 'a' };
  assert.equal(keyFilters([row], ['UUID', 'Active'], TYPES, 'V4')[0].filter, '(UUID eq 0005 and Active eq true)');
  assert.equal(keyFilters([row], ['UUID', 'Active'], TYPES, 'V2')[0].filter, "(UUID eq guid'0005' and Active eq true)");
  assert.equal(keyFilters(onlyA("O'1", '2'), ['ID'], TYPES, 'V4')[0].filter, "ID eq 'O''1' or ID eq '2'");
});

test('key filter: split into requests, every row in exactly one', () => {
  const rows = onlyA(...Array.from({ length: 45 }, (_, i) => `N${i}`));
  const batches = keyFilters(rows, ['ID'], TYPES, 'V4');
  assert.deepEqual(batches.map(b => b.rows.length), [20, 20, 5]);
  assert.deepEqual(batches.flatMap(b => b.rows), rows);
  const long = keyFilters(onlyA('x'.repeat(1000), 'y'.repeat(1000), 'z'), ['ID'], TYPES, 'V4');
  assert.deepEqual(long.map(b => b.rows.length), [1, 2]);
});

test('key filter: rows without a complete key are left out', () => {
  assert.deepEqual(keyFilters([{ a: { ID: null }, status: 'a' }, { a: { X: 1 }, status: 'a' }], ['ID'], TYPES, 'V4'), []);
  assert.deepEqual(keyFilters(onlyA('1'), [], TYPES, 'V4'), []);
});

test('key filter: keeps the columns, drops the filter and the page', () => {
  assert.deepEqual(
    keyFilterParams({ entity_set: 'Orders', select: 'ID', expand: '_Items', filter: 'x', orderby: 'ID', top: 5, skip: 5, count: true, skiptoken: 't' }, 'F'),
    { entity_set: 'Orders', key: null, select: 'ID', expand: '_Items', filter: 'F', orderby: null, top: null, skip: null, count: false, skiptoken: null },
  );
});

test('check: a row the other user gets by key turns into a match', () => {
  const rows = onlyA('1', '2');
  const unknown = judgeByKey(rows, ['ID'], { a: orders('1', '2'), b: [order('2', { Status: 'X' })] });
  assert.equal(unknown, 0);
  assert.deepEqual(rows.map(r => [r.status, r.verdict]), [['a', 'missing'], ['different', 'elsewhere']]);
  assert.deepEqual(rows[1].fields, ['Status']);
});

test('check: works for the rows of the second user too', () => {
  const rows = compareRows([], orders('1', '2'), ['ID'], PAGES).rows;
  judgeByKey(rows, ['ID'], { a: orders('1'), b: orders('1', '2') });
  assert.deepEqual(rows.map(r => [r.status, r.verdict]), [['same', 'elsewhere'], ['b', 'missing']]);
});

test('check: no verdict when the owner does not get the row back either', () => {
  // The service answers a filter on the key with nothing, for everybody.
  const rows = onlyA('1', '2');
  assert.equal(judgeByKey(rows, ['ID'], { a: [], b: [] }), 2);
  assert.ok(rows.every(isOpen));
});

test('check: no verdict when the service ignored the filter', () => {
  const rows = onlyA('1');
  assert.equal(judgeByKey(rows, ['ID'], { a: orders('1', '2', '3'), b: orders('2', '3') }), 1);
  assert.ok(isOpen(rows[0]));
});

test('check: no verdict when the server held rows back', () => {
  const rows = onlyA('1');
  assert.equal(judgeByKey(rows, ['ID'], { a: orders('1'), b: [] }, { a: false, b: true }), 1);
});

// ── What is shown ──

test('columns: system fields only where they differ, bookkeeping never', () => {
  const row = (id, edit) => ({ ID: id, Name: 'x', '@odata.etag': id, SAP__Messages: [], __EntityControl: { Deletable: true }, __OperationControl: { Edit: edit } });
  const { rows } = compareRows([row('1', true)], [row('1', false)], ['ID'], COMPLETE);
  assert.deepEqual(comparisonColumns(rows, ['ID']), ['ID', 'Name', '__OperationControl']);
});

test('columns: of both sides, and only what differs beside the key', () => {
  const { rows } = compareRows([{ ID: '1', A: 1, B: 1 }], [{ ID: '1', A: 1, B: 2, C: 3 }], ['ID'], COMPLETE);
  assert.deepEqual(comparisonColumns(rows, ['ID']), ['ID', 'A', 'B', 'C']);
  assert.deepEqual(comparisonColumns(rows, ['ID'], true), ['ID', 'B', 'C']);
});

test('columns: a navigation that was not expanded is no column', () => {
  const row = { ID: '1', to_Items: { __deferred: { uri: 'x' } }, to_Supplier: { ID: 'S' } };
  assert.deepEqual(comparisonColumns(compareRows([row], [row], ['ID'], COMPLETE).rows, ['ID']), ['ID', 'to_Supplier']);
});

test('columns: the key comes first', () => {
  const { rows } = compareRows([{ Amount: 1, Pos: 1, ID: '1' }], [{ Amount: 1, Pos: 1, ID: '1' }], ['ID', 'Pos'], COMPLETE);
  assert.deepEqual(comparisonColumns(rows, ['ID', 'Pos']), ['ID', 'Pos', 'Amount']);
});

test('copy: one line for equal rows, one per user where they differ', () => {
  const labels = { a: 'DEV', b: 'BIZ' };
  const { rows } = compareRows(
    [order('1'), order('2'), order('3')], [order('1'), order('2', { Status: 'X' })], ['ID'], { a: true, b: false },
  );
  assert.deepEqual(comparisonRecords(rows, ['ID', 'Status'], labels), [
    { Compared: 'same', 'Read as': 'DEV, BIZ', ID: '1', Status: 'O' },
    { Compared: 'different', 'Read as': 'DEV', ID: '2', Status: 'O' },
    { Compared: 'different', 'Read as': 'BIZ', ID: '2', Status: 'X' },
    { Compared: 'only on the page of DEV', 'Read as': 'DEV', ID: '3', Status: 'O' },
  ]);
});

test('words: "not returned" only with a verdict', () => {
  const labels = { a: 'DEV', b: 'BIZ' };
  assert.equal(statusText({ status: 'b', verdict: null }, labels), 'only on the page of BIZ');
  assert.equal(statusText({ status: 'b', verdict: 'missing' }, labels), 'not returned to DEV');
});

test('errors: the same message of both sides counts once', () => {
  assert.ok(sameError({ error: 'x' }, { error: 'x' }));
  assert.ok(!sameError({ error: 'x' }, { error: 'y' }));
  assert.ok(!sameError({}, {}));
});

let failures = 0;
for (const { name, fn } of tests) {
  try {
    fn();
    console.log(`ok    ${name}`);
  } catch (e) {
    failures++;
    console.log(`FAIL  ${name}\n      ${String(e.message || e).split('\n').join('\n      ')}`);
  }
}
if (failures) {
  console.log(`\n${failures} of ${tests.length} test(s) failed`);
  process.exit(1);
}
console.log(`\nok: ${tests.length} comparison tests`);

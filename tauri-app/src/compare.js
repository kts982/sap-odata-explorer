// ── Comparing the answers of two users to one query ──
//
// Pure functions, no DOM and no requests: which row of the one answer is
// which row of the other, what differs in it, and what may be said about a
// row that only one of them holds.
//
// That last point is the reason this module is careful. Two users with the
// same $top get two different pages: a user who may read every second order
// gets orders 2, 4, … 40 where the other gets 1, 2, … 20. A row that is on
// one page only says nothing about the other user, unless that user's
// answer is complete (`answerIsComplete`) or was asked for the row by its
// key (`judgeByKey`). Until then the row's `verdict` stays null.
//
// The two sides are called `a` (the tab's user) and `b` (the other one).

import { extractTotalCount, formatODataLiteral, isGiven, nextLinkPosition } from './format.js';

export const otherSide = side => (side === 'a' ? 'b' : 'a');

const isObject = v => v !== null && typeof v === 'object';

// Bookkeeping of the protocol: links and etags, at any depth. They carry no
// business data, and an etag may differ although the values are the same.
const isBookkeeping = name => name.includes('@') || name === '__metadata' || name === '__deferred';

// Fields SAP adds to a row beside its data: messages, and what may be done
// with the row (`__EntityControl`, `__OperationControl`, `#…<action>`). The
// grid leaves them out; a comparison shows them where they differ, because
// they can depend on the user.
export const isSystemField = name => name.startsWith('__') || name.startsWith('SAP__') || name.startsWith('#');

// ── Values ──

export function sameValue(x, y) {
  if (x === y) return true;
  if (!isObject(x) || !isObject(y) || Array.isArray(x) !== Array.isArray(y)) return false;
  if (Array.isArray(x)) return x.length === y.length && x.every((v, i) => sameValue(v, y[i]));
  const names = new Set([...Object.keys(x), ...Object.keys(y)].filter(n => !isBookkeeping(n)));
  return [...names].every(n => sameValue(x[n], y[n]));
}

// The names of the fields whose values differ. A field that only one of
// the rows has counts as different.
export function differingFields(rowA, rowB) {
  const names = new Set([...Object.keys(rowA), ...Object.keys(rowB)]);
  return [...names].filter(n => !isBookkeeping(n) && !sameValue(rowA[n], rowB[n]));
}

// The members of two objects that differ, as [path, valueA, valueB]:
// `__OperationControl` → [['Edit', true, false]].
export function differingMembers(x, y, prefix = '') {
  if (!isObject(x) || !isObject(y) || Array.isArray(x) || Array.isArray(y)) return [[prefix, x, y]];
  return differingFields(x, y).flatMap(n =>
    (isObject(x[n]) && isObject(y[n]) ? differingMembers(x[n], y[n], `${prefix}${n}/`) : [[prefix + n, x[n], y[n]]]));
}

// ── Identity ──

const byKeys = keys => row =>
  (keys.length && keys.every(k => row[k] !== undefined) ? JSON.stringify(keys.map(k => row[k])) : null);
const byEntityId = row => {
  const id = (row.__metadata && (row.__metadata.id || row.__metadata.uri)) || row['@odata.id'] || row['@id'];
  return typeof id === 'string' ? id : null;
};

// How to tell which row is which: `{ kind, of(row) }`. By the key
// properties if every row has them, else by the entity's own address (V2
// sends it with every row, also when $select leaves the key out). Null when
// neither is there: the rows cannot be matched.
export function rowIdentity(rows, keys) {
  const every = of => rows.every(r => of(r) !== null);
  const key = byKeys(keys || []);
  if ((keys || []).length && every(key)) return { kind: 'key', of: key };
  if (rows.length && every(byEntityId)) return { kind: 'id', of: byEntityId };
  return null;
}

// Services exist that return several rows with one key. The nth of them on
// the one side is matched with the nth on the other.
function numbered(rows, of) {
  const seen = new Map();
  let repeated = 0;
  const ids = rows.map(row => {
    const id = of(row);
    const n = seen.get(id) || 0;
    seen.set(id, n + 1);
    if (n) repeated++;
    return n ? `${id}#${n}` : id;
  });
  return { ids, repeated };
}

// ── Matching ──

// Whether `data` holds every row the user gets for this query, so that a
// row missing from it is a row the user does not get. Only the total proves
// it: a server may cut a page short without saying so.
export function answerIsComplete(data, params, rowCount) {
  if (params.key) return true;
  if (params.skiptoken || params.skip || nextLinkPosition(data)) return false;
  const total = extractTotalCount(data);
  if (total !== null) return rowCount >= total;
  return rowCount === 0 && params.top !== 0;
}

// Match the rows of two answers. Returns null when they cannot be matched,
// else
//   rows     — in the order of `a`. Between two rows both have, first those
//              only `a` has, then those only `b` has. Each
//              { a, b, status, fields, verdict }:
//     status  — 'same' | 'different' | 'a' | 'b' (only that side has it)
//     fields  — the names of the differing fields
//     verdict — for a row of one side: 'missing' (the other user does not
//               get it) or null (not known, it may be on another page).
//               For a matched row: 'elsewhere' when the row of one side was
//               read by its key (`judgeByKey`), else null.
//   repeated — rows whose key occurred before in the same answer
//
// `complete` = { a, b }: see answerIsComplete.
export function compareRows(rowsA, rowsB, keys, complete) {
  const identity = rowIdentity([...rowsA, ...rowsB], keys);
  if (!identity && rowsA.length && rowsB.length) return null;
  const of = identity ? identity.of : () => '';
  const a = numbered(rowsA, of);
  const b = numbered(rowsB, of);
  const inA = new Set(a.ids);
  const indexInB = new Map(b.ids.map((id, i) => [id, i]));

  // Rows only `b` has, by the matched row they follow (null = none).
  const onlyB = new Map([[null, []]]);
  let anchor = null;
  rowsB.forEach((row, i) => {
    if (inA.has(b.ids[i])) {
      anchor = b.ids[i];
      if (!onlyB.has(anchor)) onlyB.set(anchor, []);
    } else {
      onlyB.get(anchor).push({ a: null, b: row, status: 'b', fields: [], verdict: complete.a ? 'missing' : null });
    }
  });

  const rows = [];
  let waiting = onlyB.get(null);
  rowsA.forEach((row, i) => {
    const other = indexInB.get(a.ids[i]);
    if (other === undefined) {
      rows.push({ a: row, b: null, status: 'a', fields: [], verdict: complete.b ? 'missing' : null });
      return;
    }
    rows.push(...waiting, matched(row, rowsB[other], null));
    waiting = onlyB.get(a.ids[i]);
  });
  rows.push(...waiting);
  return { rows, repeated: a.repeated + b.repeated, matchedBy: identity ? identity.kind : null };
}

function matched(a, b, verdict) {
  const fields = differingFields(a, b);
  return { a, b, status: fields.length ? 'different' : 'same', fields, verdict };
}

export const isOpen = row => (row.status === 'a' || row.status === 'b') && row.verdict === null;

export function countByStatus(rows) {
  const counts = { all: rows.length, same: 0, different: 0, a: 0, b: 0, open: 0 };
  for (const row of rows) {
    counts[row.status]++;
    if (isOpen(row)) counts.open++;
  }
  return counts;
}

// ── Asking for single rows ──

// `(K1 eq … and K2 eq …)` for one row, null without a complete key.
function keyClause(row, keys, typeByName, version) {
  if (!keys.length || keys.some(k => row[k] === undefined || row[k] === null)) return null;
  const terms = keys.map(k => `${k} eq ${formatODataLiteral(row[k], typeByName[k] || 'Edm.String', version)}`);
  return terms.length > 1 ? `(${terms.join(' and ')})` : terms[0];
}

// The filters that ask for `rows` (of compareRows) by their keys, several
// rows per request: [{ filter, rows }]. The length is limited because the
// filter travels in the URL. Rows without a complete key are left out.
const MAX_FILTER_CHARS = 1800;
const MAX_ROWS_PER_FILTER = 20;
export function keyFilters(rows, keys, typeByName, version) {
  const batches = [];
  let batch = null;
  for (const row of rows) {
    const clause = keyClause(row.a || row.b, keys, typeByName, version);
    if (!clause) continue;
    if (!batch || batch.rows.length >= MAX_ROWS_PER_FILTER || batch.filter.length + clause.length > MAX_FILTER_CHARS) {
      batch = { filter: clause, rows: [row] };
      batches.push(batch);
    } else {
      batch.filter += ` or ${clause}`;
      batch.rows.push(row);
    }
  }
  return batches;
}

// The query that reads the rows of one filter: the columns of the compared
// query, without its $filter. The question is whether the user gets the
// row, not whether it also matches the query for them.
export function keyFilterParams(params, filter) {
  return {
    ...params, key: null, filter, orderby: null, top: null, skip: null, skiptoken: null, count: false,
  };
}

// Judge `rows`, which one side has and the other did not return, after both
// users were asked for them by key. `answers` = { a, b }: the rows each got,
// `more` = { a, b }: whether the server held some back (a next link).
//
// The side that has the row is asked as well, and has to get it again:
// services exist that ignore a filter on the key, or answer it with
// nothing. Without that control "not returned" would prove nothing.
// Returns the number of rows that stay unknown.
export function judgeByKey(rows, keys, answers, more = { a: false, b: false }) {
  const of = byKeys(keys);
  const got = { a: new Map(answers.a.map(r => [of(r), r])), b: new Map(answers.b.map(r => [of(r), r])) };
  const asked = new Set(rows.map(r => of(r.a || r.b)));
  // Rows nobody asked for: the service did not apply the filter.
  const ignored = [...answers.a, ...answers.b].some(r => !asked.has(of(r)));
  let unknown = 0;
  for (const row of rows) {
    const owner = row.status;
    const other = otherSide(owner);
    const id = of(row[owner]);
    const found = got[other].get(id);
    if (found) {
      row[other] = found;
      Object.assign(row, matched(row.a, row.b, 'elsewhere'));
    } else if (!ignored && !more[other] && got[owner].has(id)) {
      row.verdict = 'missing';
    } else {
      unknown++;
    }
  }
  return unknown;
}

// ── Columns ──

// V2 sends a link in place of a navigation property that was not expanded.
const isDeferred = value => !!value && typeof value === 'object' && '__deferred' in value;

// The columns to show for `rows`: the key, which says what is compared, the
// other data fields of both sides in the order they arrive in, then the
// system fields that differ somewhere. With
// `onlyDifferences`, the key and the fields that differ: an entity with a
// hundred columns hides one changed value.
export function comparisonColumns(rows, keys, onlyDifferences = false) {
  const data = new Set();
  const system = new Set();
  const differing = new Set(rows.flatMap(r => r.fields));
  for (const row of rows) {
    for (const side of [row.a, row.b]) {
      for (const name of side ? Object.keys(side) : []) {
        if (isBookkeeping(name) || isDeferred(side[name])) continue;
        if (!isSystemField(name)) data.add(name);
        else if (differing.has(name)) system.add(name);
      }
    }
  }
  const keyFields = (keys || []).filter(k => data.delete(k));
  const others = [...data, ...system];
  return [...keyFields, ...(onlyDifferences ? others.filter(name => differing.has(name)) : others)];
}

// The compared rows as flat records for "copy TSV / CSV": one line per row
// both users get alike, two lines where the values differ, each with the
// user it was read as.
export function comparisonRecords(rows, columns, labels) {
  const pick = row => Object.fromEntries(columns.map(c => [c, row[c]]));
  return rows.flatMap(row => {
    const sides = row.status === 'same' ? ['a'] : ['a', 'b'].filter(s => row[s]);
    return sides.map(side => ({
      Compared: statusText(row, labels),
      'Read as': row.status === 'same' ? `${labels.a}, ${labels.b}` : labels[side],
      ...pick(row[side]),
    }));
  });
}

// What is known about a row, in words.
export function statusText(row, labels) {
  if (row.status === 'same') return 'same';
  if (row.status === 'different') return 'different';
  const other = labels[otherSide(row.status)];
  return row.verdict === 'missing' ? `not returned to ${other}` : `only on the page of ${labels[row.status]}`;
}

// Whether both sides failed with the same message: then it is about the
// query, and once is enough.
export function sameError(sideA, sideB) {
  return isGiven(sideA.error) && sideA.error === sideB.error;
}

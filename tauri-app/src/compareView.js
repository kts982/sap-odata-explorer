// ── The grid of a comparison ──
//
// Shows `tab._comparison` (see compareRun.js): who got how many rows, SAP's
// message where a user got none, filters by outcome, and one grid with the
// rows of both. The first user is blue, the second cyan, throughout.
//
// Wording: "not returned to X" only for rows with a verdict. For a row that
// is merely on one page the grid says just that, and offers the check. SAP
// does not say why a user does not get a row, so neither does this.

import { state } from './state.js';
import { safeHtml, raw } from './html.js';
import { getActiveTab } from './tabs.js';
import { hideStatsBar, showStatsBar } from './executor.js';
import { checkableRows } from './compareRun.js';
import {
  comparisonColumns, comparisonRecords, countByStatus, differingMembers, isOpen, isSystemField, otherSide, sameError, statusText,
} from './compare.js';

const SIDES = ['a', 'b'];
const COLOR = { a: 'text-ox-blue', b: 'text-ox-electric' };
const number = n => n.toLocaleString();
const labelsOf = run => ({ a: run.users.a.label, b: run.users.b.label });

// One line for the status bar.
export function comparisonSummary(run) {
  const labels = labelsOf(run);
  const failed = SIDES.filter(n => run.sides[n].error);
  if (failed.length) {
    return failed.map(n => `${labels[n]}: ${run.sides[n].error.split('\n')[0]}`).join(' · ');
  }
  if (!run.result) return 'The rows of the two users cannot be matched';
  const { rows } = run.result;
  const c = countByStatus(rows);
  const parts = [`${c.same} same`, `${c.different} different`];
  for (const side of SIDES) {
    const missing = rows.filter(r => r.status === side && !isOpen(r)).length;
    if (missing || !c.open) parts.push(`${missing} only ${labels[side]}`);
  }
  if (c.open) parts.push(`${c.open} on one page only`);
  return parts.join(', ');
}

// A filter above the grid was clicked.
export function showComparedRows(show) {
  const tab = getActiveTab();
  if (!tab?._comparison) return;
  tab._comparison.show = show;
  renderComparison(tab);
}

export function renderComparison(tab) {
  const run = tab._comparison;
  const labels = labelsOf(run);
  state.expandedDataStore = {};

  const rows = visibleRows(run);
  const columns = comparisonColumns(rows, run.keys, run.show === 'different');
  state.lastResultRows = run.result
    ? comparisonRecords(rows, columns, labels)
    : rows.map(r => ({ 'Read as': labels[r.status], ...(r.a || r.b) }));

  document.getElementById('resultsArea').innerHTML = safeHtml`
    <div class="h-full flex flex-col">
      <div class="shrink-0 border-b border-ox-border">
        ${raw(renderSides(run, labels))}
        ${raw(run.result ? renderFilters(run, labels) : '')}
        ${raw(renderNotes(run, labels))}
      </div>
      <div class="flex-1 overflow-auto">${raw(renderGrid(run, rows, columns, labels))}</div>
    </div>`;

  const answered = SIDES.map(n => run.sides[n]).filter(s => s.rows);
  if (answered.length) {
    const size = new Blob(answered.map(s => JSON.stringify(s.data))).size;
    showStatsBar(rows.length, size, Math.max(...answered.map(s => s.elapsed)));
  } else {
    hideStatsBar();
  }
  // Two users have two positions: no paging inside a comparison.
  document.getElementById('statPager').classList.add('hidden');
  tab._paging = null;
}

// Rows of the grid. Without a comparison, the rows of whoever got some, in
// the shape of compareRows but with no claim about the other user.
function visibleRows(run) {
  if (run.result) return run.result.rows.filter(r => run.show === 'all' || r.status === run.show);
  return SIDES.flatMap(n => (run.sides[n].rows || []).map(row => ({
    a: null, b: null, [n]: row, status: n, fields: [], verdict: null, plain: true,
  })));
}

function renderSides(run, labels) {
  const both = sameError(run.sides.a, run.sides.b);
  const card = (names, side) => {
    const who = names.map(n => safeHtml`<span class="${COLOR[n]} font-medium">${labels[n]}</span>`).join(' and ');
    if (side.error) {
      const tone = side.problem?.kind === 'needed' ? 'text-ox-amber' : 'text-ox-red';
      return safeHtml`
        <div class="flex-1 min-w-0 px-4 py-2">
          <div>${raw(who)}</div>
          <div class="${tone} whitespace-pre-wrap break-words">${side.error}</div>
        </div>`;
    }
    const total = side.total === null ? '' : ` of ${number(side.total)}`;
    return safeHtml`
      <div class="flex-1 min-w-0 px-4 py-2">
        ${raw(who)}
        <span class="text-ox-text ml-2">${number(side.rows.length)}${total} row${side.rows.length === 1 && !total ? '' : 's'}</span>
        <span class="text-ox-dim ml-2">${side.elapsed}ms</span>
      </div>`;
  };
  const cards = both ? card(SIDES, run.sides.a) : SIDES.map(n => card([n], run.sides[n])).join('');
  return safeHtml`<div class="flex text-xs font-mono divide-x divide-ox-border">${raw(cards)}</div>`;
}

function renderFilters(run, labels) {
  const c = countByStatus(run.result.rows);
  const chips = [['all', 'All'], ['same', 'Same'], ['different', 'Different'], ['a', `Only ${labels.a}`], ['b', `Only ${labels.b}`]]
    .map(([show, label]) => safeHtml`
      <button type="button" class="btn-ghost text-[11px] px-2 py-0.5 rounded-sm ${run.show === show ? 'run-as-active' : ''}" data-action="compare-show" data-show="${show}">${label} ${number(c[show])}</button>`)
    .join('');
  return safeHtml`<div class="flex flex-wrap items-center gap-1 px-4 pb-2">${raw(chips)}</div>`;
}

function renderNotes(run, labels) {
  const notes = [];
  const note = (text, extra = '') => notes.push(safeHtml`<div class="px-4 pb-2 text-[11px] text-ox-amber whitespace-pre-wrap">${text} ${raw(extra)}</div>`);
  const { sides, result } = run;
  if (!result && sides.a.rows && sides.b.rows) {
    note('The rows cannot be matched, because they carry no key. Add the key fields to $select, or leave $select empty. Below are the rows of both, one user after the other.');
  } else if (!result && (sides.a.rows || sides.b.rows)) {
    const ok = sides.a.rows ? 'a' : 'b';
    note(`Nothing to compare with: these are the rows of ${labels[ok]}.`);
  }
  if (result) {
    const { open } = countByStatus(result.rows);
    if (open) {
      const checkable = checkableRows(run).length;
      const button = run.checking
        ? '<span class="text-ox-dim">checking...</span>'
        : checkable ? safeHtml`<button type="button" class="btn-ghost text-[11px] px-2 py-0.5 rounded-sm" data-action="compare-check" title="Ask both users for exactly these rows, by key">Check by key</button>` : '';
      note(`${number(open)} row(s) are on the page of one user only. The other user may get them on another page.`, button);
    }
    if (result.repeated) {
      note(`${number(result.repeated)} row(s) repeat the key of another row. They are matched in the order they came in.`);
    }
  }
  if (run.note) note(run.note);
  return notes.join('');
}

function renderGrid(run, rows, columns, labels) {
  if (rows.length === 0) {
    const text = !run.result && !run.sides.a.rows && !run.sides.b.rows ? ''
      : run.show === 'all' ? 'No rows for either user' : 'No such rows';
    return safeHtml`<div class="p-4 text-ox-dim text-sm">${text}</div>`;
  }
  const head = ['', ...columns].map(name => safeHtml`
    <th class="text-left px-3 py-1.5 bg-ox-panel text-ox-dim border-b border-ox-border font-medium sticky top-0" title="${name}">${columnTitle(name)}</th>`).join('');
  const body = rows.map((row, i) => {
    const cells = columns.map(name => renderCell(row, name, `c${i}`, labels)).join('');
    return safeHtml`
      <tr class="hover:bg-ox-amberGlow border-b border-ox-border/30 align-top">
        <td class="px-3 py-1 whitespace-nowrap text-[11px]">${raw(renderStatus(row, i, labels))}</td>
        ${raw(cells)}
      </tr>`;
  }).join('');
  return safeHtml`
    <table class="w-full text-xs font-mono border-collapse">
      <thead><tr>${raw(head)}</tr></thead>
      <tbody>${raw(body)}</tbody>
    </table>`;
}

// `#com.sap.gateway.srvd.….v0001.acceptTravel` is an action the row offers.
const columnTitle = name => (name.startsWith('#') ? `#${name.split('.').pop()}` : name);

function renderStatus(row, i, labels) {
  const key = `row_${i}`;
  state.expandedDataStore[key] = row.status === 'same' ? row.a
    : row.a && row.b ? { [labels.a]: row.a, [labels.b]: row.b } : row.a || row.b;
  const copy = safeHtml`<button class="copy-btn row-copy-btn" data-action="copy-row" data-key="${key}" title="Copy row as JSON">&#10697;</button>`;
  if (row.plain) return safeHtml`${raw(copy)} <span class="${COLOR[row.status]}">${labels[row.status]}</span>`;
  const tone = row.status === 'same' ? 'text-ox-dim' : row.status === 'different' ? 'text-ox-amber' : COLOR[row.status];
  const where = row.verdict === 'elsewhere' ? 'One of the users has this row on another page; it was read by its key.' : '';
  return safeHtml`${raw(copy)} <span class="${tone}" title="${where}">${statusText(row, labels)}${where ? ' *' : ''}</span>`;
}

function renderCell(row, name, prefix, labels) {
  if (!row.fields.includes(name)) {
    // A system column is here for the rows where it differs.
    if (isSystemField(name)) return '<td class="px-3 py-1"></td>';
    const side = row.a ? 'a' : 'b';
    return safeHtml`<td class="px-3 py-1 whitespace-nowrap ${row.status === 'same' || row.status === 'different' ? 'text-ox-text' : COLOR[side]}">${raw(renderValue(row[side][name], name, `${prefix}_${side}_${name}`))}</td>`;
  }
  const line = (side, html) => safeHtml`<div class="${COLOR[side]}" title="${labels[side]}">${raw(html)}</div>`;
  // An empty text would leave its line blank, as if that user had no value.
  const valueOf = side => (row[side][name] === '' ? "''" : renderValue(row[side][name], name, `${prefix}_${side}_${name}`, ''));
  const content = isSystemField(name)
    ? renderSystemDifference(row, name, labels)
    : SIDES.map(side => line(side, valueOf(side))).join('');
  return safeHtml`<td class="px-3 py-1 whitespace-nowrap bg-ox-amberGlow">${raw(content)}</td>`;
}

// What differs inside a control field, e.g. `Edit` true for the one user
// and false for the other. An action is offered to one of them only.
function renderSystemDifference(row, name, labels) {
  if (name.startsWith('#') && (row.a[name] === undefined || row.b[name] === undefined)) {
    const side = row.a[name] === undefined ? 'b' : 'a';
    return safeHtml`<span class="${COLOR[side]}">offered to ${labels[side]}, not to ${labels[otherSide(side)]}</span>`;
  }
  return differingMembers(row.a[name], row.b[name]).map(([path, a, b]) => safeHtml`
    <div><span class="text-ox-dim">${path}</span>
      <span class="${COLOR.a}" title="${labels.a}">${shortValue(a)}</span>
      <span class="${COLOR.b}" title="${labels.b}">${shortValue(b)}</span></div>`).join('');
}

const shortValue = v => (v === undefined ? 'not sent' : v === null ? '—' : typeof v === 'object' ? JSON.stringify(v) : String(v));

// An empty value is dimmed, but not where it is one of two that differ:
// there its colour says whose it is.
function renderValue(value, name, storeKey, emptyTone = 'text-ox-dim') {
  if (value === null || value === undefined || typeof value !== 'object') {
    if (value === null || value === undefined) return safeHtml`<span class="${emptyTone}">${shortValue(value)}</span>`;
    return safeHtml`<span class="cursor-pointer" data-action="cell-click" data-cell-col="${name}" data-cell-val="${String(value)}">${String(value)}</span>`;
  }
  // V2 wraps an expanded collection in { results: [...] }.
  const nested = Array.isArray(value) ? value : value.results || value;
  state.expandedDataStore[storeKey] = nested;
  const label = Array.isArray(nested) ? `${nested.length} item${nested.length === 1 ? '' : 's'}` : 'object';
  return safeHtml`<span class="expand-badge text-[10px] px-1.5 py-0.5 rounded-sm font-mono inline-block cursor-pointer" data-action="nested" data-key="${storeKey}" data-col="${name}">${label}</span>`;
}

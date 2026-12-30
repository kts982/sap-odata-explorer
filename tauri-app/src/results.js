// ── Results renderer + nested data + copy + filter tooltip ──
//
// Three concerns folded together because they share `extractRows`,
// the per-tab `state.expandedDataStore`, and the on-screen results
// table:
//   - extractRows + renderResults + renderJson — main view of the run.
//   - showNestedData / showNestedPanel — the floating panel that
//     materialises when the user clicks an array / object cell.
//   - copyColumnValues / copyRowAsJson / copyODataUrl — the in-grid
//     copy actions.
//   - showFilterTooltip / hideFilterTooltip / applyFilterFromTooltip
//     — click-a-cell to filter on its value.
//
// Closes the valueList -> app.js circular (extractRows lives here now)
// and the executor -> app.js circular (renderJson + renderResults +
// extractRows). All imports flow downward — no app.js circular.

import { state } from './state.js';
import { safeHtml, raw } from './html.js';
import {
  formatDisplayValue,
  criticalityDot,
  formatODataLiteral,
  serviceODataVersion,
  buildCliCommand,
  extractTotalCount,
  pagingInfo,
  toDelimited,
  keyPredicate,
} from './format.js';
import { isOfflineProfile } from './auth.js';
import { setStatus } from './status.js';
import { getActiveTab, currentDescribeInfo } from './tabs.js';
import {
  showStatsBar,
  hideStatsBar,
  executeQuery,
  buildODataUrl,
  readQueryParams,
} from './executor.js';
import { copyToClipboard } from './clipboard.js';
import { tabScope, timedInvoke } from './api.js';
import { currentRunAs, runAsErrorText } from './runAs.js';

const COPY_ICON_HTML = '<svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>';

export function extractRows(data) {
  if (!data) return null; // no entity at the end of a navigation
  if (data.d) {
    if (data.d.results) return data.d.results;
    return [data.d];
  }
  if (data.value) return data.value;
  // V4 single entity (key read, to-one navigation): the properties sit at
  // the top level next to @odata.context.
  if (data['@odata.context'] !== undefined) return [data];
  return null;
}

export function renderResults(data, elapsedMs, params) {
  const rows = extractRows(data);
  const jsonSize = new Blob([JSON.stringify(data)]).size;
  closeNestedPanel();
  if (!rows || rows.length === 0) {
    state.expandedDataStore = {};
    state.lastResultRows = [];
    // $top=0 with a count asks for the total alone.
    const total = extractTotalCount(data);
    const message = total ? `No rows returned — ${total.toLocaleString()} in total` : 'No results';
    document.getElementById('resultsArea').innerHTML =
      safeHtml`<div class="p-4 text-ox-dim text-sm">${message}</div>`;
    setStatus(message);
    // "next" went past the last row: keep the bar for the way back.
    if (renderPager(data, params || {}, 0).prev) showStatsBar(0, jsonSize, elapsedMs || 0);
    else hideStatsBar();
    return;
  }

  state.expandedDataStore = {};
  state.lastResultRows = rows;
  const first = rows[0];

  const scalarCols = [];
  const nestedCols = [];
  for (const k of Object.keys(first)) {
    if (k.startsWith('@') || k === '__metadata') continue;
    const val = first[k];
    if (val !== null && typeof val === 'object') {
      nestedCols.push(k);
    } else {
      scalarCols.push(k);
    }
  }

  // SAP-View-driven reshaping: column order from UI.LineItem, plus a
  // propByName lookup used below to render cells per UI.TextArrangement
  // and to hide text-companion columns when they're already folded
  // into their ID column.
  const tab = getActiveTab();
  const info = currentDescribeInfo(tab);
  const sapShape = state.sapViewEnabled && info && Array.isArray(info.properties);
  const propByName = sapShape ? new Map(info.properties.map(p => [p.name, p])) : null;
  // Text-companion columns that will be folded into their ID column's
  // cell — we skip rendering them as standalone columns when the
  // arrangement is anything other than TextSeparate.
  const foldedTextCols = new Set();
  if (sapShape) {
    for (const p of info.properties) {
      if (!p.text_path) continue;
      const arrangement = p.text_arrangement || 'textfirst';
      if (arrangement !== 'textseparate') foldedTextCols.add(p.text_path);
    }
  }
  // Reorder scalars: declared LineItem columns first in position order,
  // then whatever else the response carried (keys, RequestAtLeast
  // fields, technical columns). Only applies in SAP View.
  let orderedScalars = scalarCols;
  if (sapShape && Array.isArray(info.line_item) && info.line_item.length > 0) {
    const scalarSet = new Set(scalarCols);
    const seen = new Set();
    const head = [];
    for (const li of info.line_item) {
      const name = li && li.value_path;
      if (name && scalarSet.has(name) && !seen.has(name)) {
        head.push(name);
        seen.add(name);
      }
    }
    const tail = scalarCols.filter(c => !seen.has(c));
    orderedScalars = [...head, ...tail];
  }
  if (sapShape) {
    orderedScalars = orderedScalars.filter(c => !foldedTextCols.has(c));
  }

  // Hide SAP V4 system columns from the grid (the full row is still
  // captured in `state.expandedDataStore` so "copy row as JSON" preserves
  // them). `SAP__Messages` and `__OperationControl` are the common
  // offenders; the prefix rule covers the family.
  const isSystemField = (name) => typeof name === 'string'
    && (name.startsWith('SAP__') || name.startsWith('__'));
  const allCols = [...orderedScalars, ...nestedCols].filter(c => !isSystemField(c));

  showStatsBar(rows.length, jsonSize, elapsedMs || 0);

  const headerCells = allCols.map(col => {
    const isNested = nestedCols.includes(col);
    const label = isNested ? `${col} ↗` : col;
    const copyButton = isNested
      ? ''
      : safeHtml`
        <button class="copy-btn" data-action="copy-col" data-col="${col}" title="Copy column values">
          ${raw(COPY_ICON_HTML)}
        </button>`;
    return safeHtml`
      <th class="text-left px-3 py-1.5 bg-ox-panel text-ox-dim border-b border-ox-border font-medium sticky top-0 group">
        <span class="mr-1">${label}</span>
        ${raw(copyButton)}
      </th>`;
  }).join('');

  const rowCells = rows.map((row, i) => {
    const stripe = i % 2 === 0 ? '' : 'bg-ox-surface/50';
    const cells = allCols.map(col => {
      const val = row[col];
      if (val === null || val === undefined) {
        return '<td class="px-3 py-1 text-ox-dim">—</td>';
      }
      if (Array.isArray(val)) {
        const storeKey = `r${i}_${col}`;
        state.expandedDataStore[storeKey] = val;
        const count = val.length;
        const suffix = count !== 1 ? 's' : '';
        return safeHtml`
          <td class="px-3 py-1">
            <span class="expand-badge text-[10px] px-1.5 py-0.5 rounded-sm font-mono inline-block" data-action="nested" data-key="${storeKey}" data-col="${col}">${count} item${suffix}</span>
          </td>`;
      }
      if (typeof val === 'object') {
        const storeKey = `r${i}_${col}`;
        state.expandedDataStore[storeKey] = val;
        return safeHtml`
          <td class="px-3 py-1">
            <span class="expand-badge text-[10px] px-1.5 py-0.5 rounded-sm font-mono inline-block" data-action="nested" data-key="${storeKey}" data-col="${col}">object</span>
          </td>`;
      }

      const text = String(val);
      // SAP View: apply sap:display-format to the raw value first
      // (Date strips the time, UpperCase upcases, ...), THEN compose
      // with Common.Text per UI.TextArrangement. The raw `text` is
      // still what goes into filter-tooltip data attributes so
      // click-to-filter uses the unmodified key.
      const prop = sapShape ? propByName.get(col) : null;
      const formatted = prop && prop.display_format
        ? formatDisplayValue(text, prop.display_format, prop.edm_type)
        : text;
      let display = formatted;
      if (sapShape && prop && prop.text_path) {
        const companion = row[prop.text_path];
        const companionText = companion === null || companion === undefined
          ? ''
          : String(companion);
        const arr = prop.text_arrangement || 'textfirst';
        if (arr === 'textfirst' && companionText) {
          display = `${companionText} (${formatted})`;
        } else if (arr === 'textlast' && companionText) {
          display = `${formatted} (${companionText})`;
        } else if (arr === 'textonly') {
          display = companionText || formatted;
        }
      }
      const critDot = sapShape ? criticalityDot(prop, row) : '';
      return safeHtml`
        <td class="px-3 py-1 text-ox-text whitespace-nowrap cursor-pointer" data-action="cell-click" data-cell-col="${col}" data-cell-val="${text}">
          ${raw(critDot)}${display}
        </td>`;
    }).join('');

    // Row copy button (Feature 5)
    const storeKey = `row_${i}`;
    state.expandedDataStore[storeKey] = row;
    const copyCell = safeHtml`
      <td class="px-2 py-1">
        <button class="copy-btn row-copy-btn" data-action="copy-row" data-key="${storeKey}" title="Copy row as JSON">
          ${raw(COPY_ICON_HTML)}
        </button>
        <button class="copy-btn row-copy-btn" data-action="row-detail" data-key="${storeKey}" title="Show this row as a list, with its navigation properties">&#8599;</button>
      </td>`;

    return safeHtml`
      <tr class="hover:bg-ox-amberGlow border-b border-ox-border/30 transition-colors ${stripe}" data-row-idx="${i}">
        ${raw(copyCell)}${raw(cells)}
      </tr>`;
  }).join('');

  const html = safeHtml`
    <div class="overflow-auto h-full">
      <table class="w-full text-xs font-mono border-collapse">
        <thead>
          <tr>
            <th class="text-left px-2 py-1.5 bg-ox-panel border-b border-ox-border sticky top-0 w-6"></th>
            ${raw(headerCells)}
          </tr>
        </thead>
        <tbody>${raw(rowCells)}</tbody>
      </table>
    </div>`;

  document.getElementById('resultsArea').innerHTML = html;

  // state.lastResultRows already set above for copy operations

  setStatus(`${rows.length} row(s)${nestedCols.length ? ' — click badges to view expanded data' : ''}`);
  renderPager(data, params || {}, rows.length);
}

// Range + prev / next in the stats bar. Paging state lives on the tab so
// the buttons know what the next request is.
function renderPager(data, params, rowCount) {
  const tab = getActiveTab();
  const info = pagingInfo(data, params, rowCount, tab ? tab._lastQueryPage : null);
  // One entity read by key: nothing to page through.
  if (params.key) info.next = info.prev = null;
  if (tab) tab._paging = info;
  const of = info.total !== null ? ` of ${info.total.toLocaleString()}` : '';
  let range = `rows ${info.offset + 1}–${info.offset + rowCount}${of}`;
  if (info.offset === null) range = `${rowCount} rows${of}`;
  else if (rowCount === 0) range = `no rows after ${info.offset}`;
  document.getElementById('statRange').textContent = range;
  document.getElementById('btnPagePrev').disabled = !info.prev;
  document.getElementById('btnPageNext').disabled = !info.next;
  document.getElementById('statPager').classList.toggle('hidden', !!params.key);
  return info;
}

export function goToPage(direction) {
  const page = getActiveTab()?._paging?.[direction];
  if (!page) return;
  document.getElementById('qSkip').value = page.skip || '';
  executeQuery(false, { skiptoken: page.skiptoken, page });
}

export function copyResultsDelimited(delimiter, label) {
  const rows = state.lastResultRows;
  if (!rows || rows.length === 0) {
    setStatus('No rows to copy');
    return;
  }
  copyToClipboard(toDelimited(rows, delimiter), `${rows.length} row(s) as ${label}`);
}

// One row as a vertical list (wide entities are unreadable sideways),
// with label and type from the describe info, and the entity's
// navigation properties as drill-down links.
export function showRowDetail(storeKey) {
  const row = state.expandedDataStore[storeKey];
  if (!row) return;
  const info = currentDescribeInfo(getActiveTab());
  const propByName = new Map((info && info.properties ? info.properties : []).map(p => [p.name, p]));
  const fields = Object.keys(row)
    .filter(k => !k.startsWith('@') && k !== '__metadata')
    .map(k => {
      const v = row[k];
      const prop = propByName.get(k);
      const meta = prop ? [prop.label, (prop.edm_type || '').replace(/^Edm\./, '')].filter(Boolean).join(' · ') : '';
      let value;
      if (v !== null && typeof v === 'object') {
        const key = `${storeKey}_${k}`;
        state.expandedDataStore[key] = Array.isArray(v) ? v : (v.results || v);
        value = safeHtml`<span class="expand-badge text-[10px] px-1.5 py-0.5 rounded-sm font-mono inline-block cursor-pointer" data-action="nested" data-key="${key}" data-col="${k}">${Array.isArray(v) ? `${v.length} item(s)` : 'object'}</span>`;
      } else {
        value = safeHtml`<span class="text-ox-text break-all">${v === null || v === undefined ? '—' : String(v)}</span>`;
      }
      return safeHtml`
        <tr class="border-b border-ox-border/30 align-top">
          <td class="px-2 py-0.5 text-ox-amber whitespace-nowrap">${k}</td>
          <td class="px-2 py-0.5">${raw(value)}</td>
          <td class="px-2 py-0.5 text-ox-dim whitespace-nowrap">${meta}</td>
        </tr>`;
    })
    .join('');
  const navs = info && Array.isArray(info.nav_properties) ? info.nav_properties : [];
  const navLinks = navs
    .map(n => safeHtml`<button class="btn-ghost text-[11px] px-1.5 py-0.5 rounded-sm" data-action="row-nav" data-key="${storeKey}" data-nav="${n.name}" title="Load ${n.name} for this row">${n.name}</button>`)
    .join(' ');
  const html = safeHtml`
    <div class="overflow-auto max-h-80">
      <table class="w-full text-xs font-mono border-collapse"><tbody>${raw(fields)}</tbody></table>
    </div>
    ${raw(navs.length ? safeHtml`<div class="px-3 py-2 border-t border-ox-border flex flex-wrap items-center gap-1 text-[11px]"><span class="text-ox-dim mr-1">Navigate:</span>${raw(navLinks)}</div>` : '')}`;
  showNestedPanel(`${state.currentEntitySet} — row`, html);
}

// Load `EntitySet(key)/Navigation` for a result row and show the related
// rows in the same panel.
export async function loadRowNavigation(storeKey, navigation) {
  const row = state.expandedDataStore[storeKey];
  const tab = getActiveTab();
  const info = currentDescribeInfo(tab);
  const entitySet = state.currentEntitySet;
  if (!row || !info) return;
  const typeByName = Object.fromEntries((info.properties || []).map(p => [p.name, p.edm_type]));
  const key = keyPredicate(info.keys, row, typeByName, serviceODataVersion(tab));
  if (!key) {
    setStatus('This row has no complete key (are the key columns in $select?) — cannot navigate');
    return;
  }
  setStatus(`Loading ${navigation}...`);
  const scope = tabScope('nav');
  try {
    const data = await timedInvoke('run_query', {
      profileName: state.currentProfile,
      servicePath: state.currentServicePath,
      params: {
        entity_set: entitySet,
        key,
        navigation,
        select: null,
        filter: null,
        expand: null,
        orderby: null,
        top: null,
        skip: null,
        count: false,
        skiptoken: null,
      },
      runAs: currentRunAs(tab),
    });
    if (!scope.active()) return;
    const related = extractRows(data) || [];
    const navKey = `${storeKey}__nav_${navigation}`;
    state.expandedDataStore[navKey] = related;
    setStatus(`${navigation}: ${related.length} row(s)`);
    if (related.length) showNestedData(navKey, `${entitySet}(${key})/${navigation}`);
  } catch (e) {
    if (!scope.active()) return;
    setStatus(`${navigation}: ${runAsErrorText(e).split('\n')[0]}`);
  }
}

export function showNestedData(storeKey, colName) {
  const data = state.expandedDataStore[storeKey];
  if (!data) return;

  const rows = Array.isArray(data) ? data : [data];
  if (rows.length === 0) { setStatus(`${colName}: no rows`); return; }

  const first = rows[0];
  if (typeof first !== 'object' || first === null) {
    const json = JSON.stringify(data, null, 2);
    showNestedPanel(colName, safeHtml`<pre class="text-xs font-mono text-ox-text p-3 whitespace-pre">${json}</pre>`);
    return;
  }

  const cols = Object.keys(first).filter(k => !k.startsWith('@') && k !== '__metadata');
  const headerCells = cols
    .map(c => safeHtml`<th class="text-left px-2 py-1 bg-ox-panel text-ox-dim border-b border-ox-border font-medium sticky top-0">${c}</th>`)
    .join('');
  const bodyRows = rows
    .map(row => {
      const cells = cols
        .map(c => {
          const v = row[c];
          const t = (v === null || v === undefined) ? '' : (typeof v === 'object' ? JSON.stringify(v) : String(v));
          return safeHtml`<td class="px-2 py-0.5 text-ox-text whitespace-nowrap">${t}</td>`;
        })
        .join('');
      return safeHtml`<tr class="border-b border-ox-border/30">${raw(cells)}</tr>`;
    })
    .join('');
  const html = safeHtml`
    <div class="overflow-auto max-h-64">
      <table class="w-full text-xs font-mono border-collapse">
        <thead><tr>${raw(headerCells)}</tr></thead>
        <tbody>${raw(bodyRows)}</tbody>
      </table>
    </div>`;
  showNestedPanel(colName, html);
}

// Closed with the rows it came from: its links address them by position.
export function closeNestedPanel() {
  document.getElementById('nestedPanel')?.remove();
}

function showNestedPanel(title, contentHtml) {
  closeNestedPanel();

  const panel = document.createElement('div');
  panel.id = 'nestedPanel';
  panel.className = 'fixed bottom-8 right-4 w-[600px] bg-ox-panel border border-ox-border rounded-lg shadow-2xl z-40';
  panel.style.animation = 'slideUp 0.2s ease';
  // contentHtml is built by callers (showNestedData, etc.) using safeHtml
  // for every interpolation, so we pass it through unescaped via raw().
  panel.innerHTML = safeHtml`
    <div class="px-4 py-2 border-b border-ox-border flex items-center justify-between">
      <div class="flex items-center gap-2">
        <div class="w-1.5 h-1.5 rounded-full bg-ox-blue"></div>
        <span class="text-xs font-mono font-medium text-ox-text">${title}</span>
      </div>
      <button data-action="close-nested" class="text-ox-dim hover:text-ox-text text-xs px-2 py-0.5 rounded-sm hover:bg-ox-hover">close</button>
    </div>
    <div class="p-2">${raw(contentHtml)}</div>
  `;
  document.body.appendChild(panel);
}

export function renderJson(data) {
  state.expandedDataStore = {};
  state.lastResultRows = null;
  hideStatsBar();
  closeNestedPanel();
  const json = JSON.stringify(data, null, 2);
  document.getElementById('resultsArea').innerHTML =
    safeHtml`<pre class="text-xs font-mono text-ox-text p-4 overflow-auto h-full whitespace-pre leading-relaxed">${json}</pre>`;
  setStatus('JSON');
}

// ══════════════════════════════════════════════════════════════
// ── COPY ACTIONS ──
// ══════════════════════════════════════════════════════════════

export function copyColumnValues(colName) {
  const rows = state.lastResultRows || [];
  const values = rows.map(r => {
    const v = r[colName];
    return (v === null || v === undefined) ? '' : String(v);
  });
  copyToClipboard(values.join('\n'), `column "${colName}"`);
}

export function copyRowAsJson(storeKey) {
  const row = state.expandedDataStore[storeKey];
  if (!row) return;
  const json = JSON.stringify(row, null, 2);
  copyToClipboard(json, 'row as JSON');
}

export function copyODataUrl() {
  const params = readQueryParams();
  if (!params) return;
  const url = buildODataUrl(params);
  if (url) copyToClipboard(url, 'OData URL');
  else setStatus('No service/entity selected');
}

// Same query as a CLI command — e.g. to hand it to an AI agent or a script.
export function copyCliCommand() {
  if (!state.currentProfile || !state.currentServicePath || !state.currentEntitySet) {
    setStatus('No service/entity selected');
    return;
  }
  if (isOfflineProfile(state.currentProfile)) {
    setStatus('Offline profiles have no data to query — the CLI can\'t run this either');
    return;
  }
  const params = readQueryParams();
  if (!params) return;
  const runAs = currentRunAs();
  copyToClipboard(
    buildCliCommand(state.currentProfile, state.currentServicePath, params, runAs),
    runAs ? `CLI command (as ${runAs}; its password goes in SAP_PASSWORD or --password)` : 'CLI command',
  );
}

// ══════════════════════════════════════════════════════════════
// ── FILTER TOOLTIP ──
// ══════════════════════════════════════════════════════════════

let filterTooltipTimeout = null;

// `col eq <literal>` for a clicked result cell, typed by the column's
// EDM type when it's a property of the described entity (Int, Decimal,
// Boolean, Guid, dates…) and spelled for the service's OData version.
// Unknown columns fall back to a quoted string.
function cellFilterClause(col, val) {
  const tab = getActiveTab();
  const info = currentDescribeInfo(tab);
  const prop = info && Array.isArray(info.properties)
    ? info.properties.find(p => p.name === col)
    : null;
  const lit = formatODataLiteral(val, prop ? prop.edm_type : 'Edm.String', serviceODataVersion(tab));
  return `${col} eq ${lit}`;
}

export function showFilterTooltip(col, val, x, y) {
  clearTimeout(filterTooltipTimeout);
  const tt = document.getElementById('filterTooltip');
  const clause = cellFilterClause(col, val);
  tt.textContent = `Filter: ${clause}`;
  tt.dataset.col = col;
  tt.dataset.clause = clause;
  tt.style.left = `${x}px`;
  tt.style.top  = `${y + 8}px`;
  tt.style.display = 'block';

  filterTooltipTimeout = setTimeout(hideFilterTooltip, 4000);
}

export function hideFilterTooltip() {
  clearTimeout(filterTooltipTimeout);
  document.getElementById('filterTooltip').style.display = 'none';
}

export function applyFilterFromTooltip() {
  const tt = document.getElementById('filterTooltip');
  const clause = tt.dataset.clause;
  if (!tt.dataset.col || !clause) return;
  document.getElementById('qFilter').value = clause;
  hideFilterTooltip();
  // Auto-run
  executeQuery(false);
}

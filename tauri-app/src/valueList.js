// ── Value-list (F4) picker ──
//
// Stateful + async. The picker modal opens for a property that has
// either an inline Common.ValueList, one or more
// Common.ValueListReferences, or both — the variant pill bar lets the
// user switch between them. Reference variants resolve lazily through
// the Tauri `resolve_value_list_reference` command and the result is
// memoised in `_vlResolveCache` so reopens stay instant.
//
// Module-level mutables (`_vl*`) are intentionally not in state.js —
// they're picker-private and have no readers outside this module.
//
// All imports flow downward — no circular back to app.js.

import { state } from './state.js';
import { safeHtml, raw } from './html.js';
import { valueListSummary, formatODataLiteral, serviceODataVersion } from './format.js';
import { setStatus } from './status.js';
import { timedInvoke } from './api.js';
import { getActiveTab, currentDescribeInfo } from './tabs.js';
import { extractRows } from './results.js';
import { currentRunAs, runAsErrorText } from './runAs.js';

// State held per-open: the full Property info, the ValueList that will
// drive the picker (inline for same-service value help, resolved for
// reference-backed), and the service path to fetch rows from (the
// current service's for inline, the F4 service's for references).
let _vlActiveProperty = null;
let _vlActiveValueList = null;
let _vlActiveServicePath = null;
// Cache resolved references across opens so reopening the same F4 is
// instant. The reference URL alone is no key: it is relative to the service,
// the same one exists on every system, and the mapping is per property.
const _vlResolveCache = new Map();
function vlCacheKey(url, propertyName) {
  return JSON.stringify([state.currentProfile, state.currentServicePath, propertyName, url]);
}
// Counts up with everything that makes an answer still on its way stale:
// opening, closing, another variant, another fetch.
let _vlSeq = 0;
// Rows on screen, for the pick handler.
let _vlRows = null;

// Known variants for the active property, in the order they appear in
// the modal's pill bar. Two kinds:
//   { kind: 'inline', valueList, servicePath: state.currentServicePath, label }
//   { kind: 'reference', url, label, resolved?: { value_list, resolved_service_path } }
// Reference variants are resolved lazily the first time they're
// selected; the result is memoized both here AND in the long-lived
// _vlResolveCache so reopens stay instant.
let _vlVariants = [];
let _vlActiveVariantIndex = 0;

export async function openValueListPicker(propertyName) {
  const tab = getActiveTab();
  const info = currentDescribeInfo(tab);
  if (!info) return;
  const prop = info.properties.find(p => p.name === propertyName);
  if (!prop) return;
  const inlineVariants = Array.isArray(prop.value_list_variants) ? prop.value_list_variants : [];
  const refs = Array.isArray(prop.value_list_references) ? prop.value_list_references : [];
  const fixedOnly = inlineVariants.length === 0 && refs.length === 0 && prop.value_list_fixed === true;
  if (fixedOnly) {
    setStatus('This property has fixed values but no ValueList mapping in this service.');
    return;
  }
  if (inlineVariants.length === 0 && refs.length === 0) {
    // V2 sap:value-list marker without a V4 mapping — surface the hint
    // rather than open an empty modal.
    if (prop.sap_value_list) {
      const flavour = prop.sap_value_list === 'fixed-values' ? 'fixed-values' : 'standard';
      setStatus(`V2 sap:value-list="${flavour}" — no mapping record in $metadata. Open the service in Fiori for a runtime-resolved picker.`);
    }
    return;
  }
  _vlActiveProperty = prop;
  _vlVariants = [];
  for (const vl of inlineVariants) {
    _vlVariants.push({
      kind: 'inline',
      valueList: vl,
      servicePath: state.currentServicePath,
      label: vl.qualifier || vl.label || vl.collection_path || 'default',
    });
  }
  for (const url of refs) {
    // Label = the human-sensible chunk of the reference URL (the F4
    // service name), e.g. "c_travelexpensebpgeneralvh".
    const label = vlReferenceLabel(url);
    const cached = _vlResolveCache.get(vlCacheKey(url, prop.name));
    _vlVariants.push({
      kind: 'reference',
      url,
      label,
      resolved: cached || null,
    });
  }
  // Clear volatile inputs on fresh open.
  const search = document.getElementById('vlSearch');
  if (search) { search.value = ''; search.classList.add('hidden'); }
  document.getElementById('valueListModal').classList.remove('hidden');
  document.getElementById('vlTitle').textContent = `Value Help · ${prop.name}`;
  document.getElementById('vlSubtitle').textContent = '';
  document.getElementById('vlMapping').textContent = '';
  document.getElementById('vlResults').innerHTML = '<div class="p-4 text-ox-dim text-[11px]">Loading…</div>';
  document.getElementById('vlStatus').textContent = 'Ready.';
  // Activate the first usable variant. selectVariant handles both
  // inline (instant) and reference (may need resolving) shapes.
  await selectVariant(0);
}

// Extract a short label from a ValueListReferences URL — the segment
// just before the matrix-params `;ps=...`, which is the F4 service's
// technical name (e.g. `c_travelexpensebpgeneralvh`).
function vlReferenceLabel(url) {
  try {
    const head = url.split(';')[0];
    const segs = head.split('/').filter(Boolean);
    return segs[segs.length - 2] || segs[segs.length - 1] || url;
  } catch {
    return url;
  }
}

// Switch the active variant. For inline variants this is synchronous.
// For reference variants, kicks off resolve_value_list_reference if
// we haven't already (cache first). Re-renders the whole picker body
// so the mapping, placeholder, and search-visibility match the new
// active ValueList.
export async function selectVariant(index) {
  if (!_vlVariants[index]) return;
  const seq = ++_vlSeq;
  _vlRows = null;
  // Until the variant is ready, Fetch has nothing to read from.
  _vlActiveValueList = null;
  _vlActiveServicePath = null;
  _vlActiveVariantIndex = index;
  const variant = _vlVariants[index];
  const tab = getActiveTab();
  const info = currentDescribeInfo(tab);
  const prop = _vlActiveProperty;
  const title = document.getElementById('vlTitle');
  const subtitle = document.getElementById('vlSubtitle');
  const mapping = document.getElementById('vlMapping');
  const filter = document.getElementById('vlFilter');
  const results = document.getElementById('vlResults');
  const status = document.getElementById('vlStatus');
  renderVlVariantBar();
  if (variant.kind === 'inline') {
    _vlActiveValueList = variant.valueList;
    _vlActiveServicePath = variant.servicePath;
    title.textContent = variant.valueList.label || `Value Help · ${prop.name}`;
    subtitle.textContent = variant.valueList.collection_path;
    mapping.textContent = `Mapping: ${valueListSummary(variant.valueList)}`;
    filter.value = buildInitialVlFilter(prop, info, variant.valueList);
    updateVlSearchVisibility();
    updateVlFilterPlaceholder();
    results.innerHTML = '<div class="p-4 text-ox-dim text-[11px]">Click Fetch to load values.</div>';
    status.textContent = 'Ready.';
    setTimeout(() => filter.focus(), 0);
    return;
  }
  // Reference variant. Resolve (cached if possible) then populate.
  if (!variant.resolved) {
    subtitle.textContent = 'resolving reference…';
    mapping.textContent = '';
    filter.value = '';
    results.innerHTML = '<div class="p-4 text-ox-dim text-[11px]">Resolving value-help service…</div>';
    status.textContent = 'Resolving…';
    const cacheKey = vlCacheKey(variant.url, prop.name);
    try {
      const resolved = await timedInvoke('resolve_value_list_reference', {
        profileName: state.currentProfile,
        servicePath: state.currentServicePath,
        referenceUrl: variant.url,
        localProperty: prop.name,
      });
      _vlResolveCache.set(cacheKey, resolved);
      variant.resolved = resolved;
      if (seq !== _vlSeq) return;
    } catch (e) {
      if (seq !== _vlSeq) return;
      status.textContent = 'Resolve error';
      results.innerHTML = safeHtml`<div class="p-4 text-ox-red text-[11px]">Could not resolve reference.\n${String(e)}</div>`;
      return;
    }
  }
  _vlActiveValueList = variant.resolved.value_list;
  _vlActiveServicePath = variant.resolved.resolved_service_path;
  title.textContent = variant.resolved.value_list.label || `Value Help · ${prop.name}`;
  subtitle.textContent = variant.resolved.value_list.collection_path;
  mapping.textContent = `Mapping: ${valueListSummary(variant.resolved.value_list)}`;
  filter.value = buildInitialVlFilter(prop, info, variant.resolved.value_list);
  updateVlSearchVisibility();
  updateVlFilterPlaceholder();
  results.innerHTML = '<div class="p-4 text-ox-dim text-[11px]">Click Fetch to load values.</div>';
  status.textContent = `Resolved → ${variant.resolved.resolved_service_path}`;
  setTimeout(() => filter.focus(), 0);
}

// Render the pill bar at the top of the picker so the user can switch
// between value-help sources. Hidden when only one variant exists.
function renderVlVariantBar() {
  const bar = document.getElementById('vlVariantBar');
  const host = document.getElementById('vlVariantPills');
  if (!bar || !host) return;
  if (_vlVariants.length <= 1) {
    bar.classList.add('hidden');
    host.innerHTML = '';
    return;
  }
  bar.classList.remove('hidden');
  host.innerHTML = _vlVariants
    .map((v, i) => {
      const active = i === _vlActiveVariantIndex;
      const base = 'text-[10px] font-semibold tracking-wide px-1.5 py-0.5 rounded-sm transition-colors';
      const onCls = 'text-ox-electric border border-ox-electric bg-ox-electric/10';
      const offCls = 'text-ox-dim border border-ox-border hover:text-ox-electric hover:border-ox-electric/50';
      const cls = active ? `${base} ${onCls}` : `${base} ${offCls}`;
      const kindGlyph = v.kind === 'reference' ? '↗' : '·';
      const title = v.kind === 'reference' ? `Resolved via reference:\n${v.url}` : 'Inline Common.ValueList';
      return safeHtml`<button type="button" class="${cls}" data-action="vl-select-variant" data-variant-index="${i}" title="${title}">${kindGlyph} ${v.label}</button>`;
    })
    .join('');
}

// Show the $search input only when the active ValueList declares
// SearchSupported=true. Hidden otherwise so services that don't accept
// $search don't offer a dead control that would 400 on fetch.
function updateVlSearchVisibility() {
  const search = document.getElementById('vlSearch');
  if (!search) return;
  const supported = _vlActiveValueList && _vlActiveValueList.search_supported === true;
  if (supported) {
    search.classList.remove('hidden');
  } else {
    search.classList.add('hidden');
    search.value = '';
  }
}

// Set the picker's $filter placeholder to a workable example using the
// first ValueListProperty from the active mapping (usually the key
// column). Saves the user from guessing that the F4's property name
// is `EWMWarehouse` and not `Warehouse`.
function updateVlFilterPlaceholder() {
  const filter = document.getElementById('vlFilter');
  if (!filter) return;
  const vl = _vlActiveValueList;
  const firstParam = vl && Array.isArray(vl.parameters)
    ? vl.parameters.find(p => p && p.value_list_property)
    : null;
  if (firstParam) {
    filter.placeholder = `$filter (e.g. startswith(${firstParam.value_list_property},'HB'))`;
  } else {
    filter.placeholder = '$filter';
  }
}

export function closeValueListPicker() {
  _vlSeq++;
  _vlRows = null;
  document.getElementById('valueListModal').classList.add('hidden');
  _vlActiveProperty = null;
  _vlActiveValueList = null;
  _vlActiveServicePath = null;
  _vlVariants = [];
  _vlActiveVariantIndex = 0;
  const bar = document.getElementById('vlVariantBar');
  const host = document.getElementById('vlVariantPills');
  if (bar) bar.classList.add('hidden');
  if (host) host.innerHTML = '';
}

// Pre-seed the VL filter with In/InOut parameter constraints by
// echoing whatever values the main $filter already has on those
// local columns. A lightweight text match — we look for
// `LocalProperty eq <literal>` or `LocalProperty eq '<literal>'`
// patterns. Anything fancier stays empty and the user can type.
function buildInitialVlFilter(prop, info, vl) {
  const mainFilter = (document.getElementById('qFilter').value || '').trim();
  if (!mainFilter) return '';
  const clauses = [];
  for (const param of vl.parameters) {
    if (param.kind !== 'in' && param.kind !== 'inout') continue;
    if (!param.local_property) continue;
    const re = new RegExp(`\\b${param.local_property}\\s+eq\\s+('[^']*'|[-\\w.]+)`);
    const m = mainFilter.match(re);
    if (m) {
      clauses.push(`${param.value_list_property} eq ${m[1]}`);
    }
    if (param.kind === 'inout' && param.local_property === prop.name) {
      // We're opening this picker specifically because the user wants
      // to set `prop`. Don't pre-filter by its own current value.
      clauses.pop();
    }
  }
  // Echo Constant parameters unconditionally — they're fixed filters.
  for (const param of vl.parameters) {
    if (param.kind === 'constant' && param.constant !== null && param.constant !== undefined) {
      // The value-help property's type isn't known here. Booleans and
      // plain integers stay bare; everything else is a string — including
      // code-like digits with a leading zero (NUMC `01`), which are
      // Edm.String in OData, and the empty constant (`''`).
      const c = String(param.constant);
      const bare = c === 'true' || c === 'false' || /^-?(0|[1-9]\d*)$/.test(c);
      const lit = bare ? c : `'${c.replace(/'/g, "''")}'`;
      clauses.push(`${param.value_list_property} eq ${lit}`);
    }
  }
  void info;
  return clauses.join(' and ');
}

export async function fetchValueListRows() {
  const prop = _vlActiveProperty;
  const vl = _vlActiveValueList;
  const servicePath = _vlActiveServicePath;
  if (!prop || !vl || !servicePath) return;
  const filter = document.getElementById('vlFilter').value.trim();
  const searchEl = document.getElementById('vlSearch');
  const searchTerm = (searchEl && !searchEl.classList.contains('hidden'))
    ? searchEl.value.trim()
    : '';
  const top = parseInt(document.getElementById('vlTop').value, 10) || 100;
  const status = document.getElementById('vlStatus');
  const results = document.getElementById('vlResults');
  const seq = ++_vlSeq;
  _vlRows = null;
  status.textContent = 'Fetching…';
  results.innerHTML = '<div class="p-4 text-ox-dim text-[11px]">Loading…</div>';
  try {
    const params = {
      entity_set: vl.collection_path,
      filter: filter || null,
      search: searchTerm || null,
      top,
    };
    // Value-help rows are data too: read as the tab's "Run as" user.
    const data = await timedInvoke('run_query', {
      profileName: state.currentProfile,
      servicePath,
      params,
      runAs: currentRunAs(),
    });
    if (seq !== _vlSeq) return;
    renderValueListRows(data, prop, vl);
  } catch (e) {
    if (seq !== _vlSeq) return;
    status.textContent = 'Fetch error';
    results.innerHTML = safeHtml`<div class="p-4 text-ox-red text-[11px] whitespace-pre-wrap">${runAsErrorText(e)}</div>`;
  }
}

function renderValueListRows(data, prop, vl) {
  const rows = extractRows(data) || [];
  const status = document.getElementById('vlStatus');
  const results = document.getElementById('vlResults');
  status.textContent = `${rows.length} row(s).`;
  if (rows.length === 0) {
    results.innerHTML = '<div class="p-4 text-ox-dim text-[11px]">No rows.</div>';
    return;
  }
  // Column order: prioritize ValueListProperty names from the mapping
  // so the picker feels task-shaped; then fill in any remaining keys.
  void prop;
  const priority = vl.parameters.map(p => p.value_list_property);
  const firstRowKeys = Object.keys(rows[0]).filter(k => !k.startsWith('__'));
  const cols = [];
  for (const k of priority) if (firstRowKeys.includes(k) && !cols.includes(k)) cols.push(k);
  for (const k of firstRowKeys) if (!cols.includes(k)) cols.push(k);
  const headerCells = cols
    .map(c => safeHtml`<th class="text-left px-3 py-1 border-b border-ox-border">${c}</th>`)
    .join('');
  const bodyRows = rows
    .map((row, i) => {
      const cells = cols
        .map(c => {
          const v = row[c];
          const shown = v === null || v === undefined ? '' : String(v);
          return safeHtml`<td class="px-3 py-1 text-ox-text">${shown}</td>`;
        })
        .join('');
      return safeHtml`
        <tr class="hover:bg-ox-electric/10 cursor-pointer border-b border-ox-border/30" data-action="vl-pick" data-row="${i}">
          ${raw(cells)}
        </tr>`;
    })
    .join('');
  const html = safeHtml`
    <table class="w-full">
      <thead class="sticky top-0 bg-ox-surface z-10">
        <tr class="text-ox-dim text-[10px]">${raw(headerCells)}</tr>
      </thead>
      <tbody>${raw(bodyRows)}</tbody>
    </table>`;
  results.innerHTML = html;
  _vlRows = rows;
}

export function pickValueListRow(rowIndex) {
  const prop = _vlActiveProperty;
  const vl = _vlActiveValueList;
  if (!prop || !vl || !_vlRows) return;
  const row = _vlRows[rowIndex];
  if (!row) return;
  const tab = getActiveTab();
  const info = currentDescribeInfo(tab);
  if (!info) return;
  const clauses = [];
  for (const param of vl.parameters) {
    // InOut and Out bind picked VL values back onto local properties.
    // In parameters are one-way (local → VL) and don't get written back.
    if (param.kind !== 'inout' && param.kind !== 'out') continue;
    if (!param.local_property) continue;
    const value = row[param.value_list_property];
    if (value === null || value === undefined) continue;
    const localProp = info.properties.find(p => p.name === param.local_property);
    const lit = formatODataLiteral(
      value,
      localProp ? localProp.edm_type : 'Edm.String',
      serviceODataVersion(tab),
    );
    clauses.push(`${param.local_property} eq ${lit}`);
  }
  if (clauses.length === 0) {
    closeValueListPicker();
    return;
  }
  // Merge into main $filter with `and`. If any of our clauses is
  // already present verbatim, drop it — this matters on the common
  // "user opens picker, picks same row twice" case.
  const filterInput = document.getElementById('qFilter');
  const existing = (filterInput.value || '').trim();
  const merged = existing
    ? [existing, ...clauses.filter(c => !existing.includes(c))].join(' and ')
    : clauses.join(' and ');
  filterInput.value = merged;
  closeValueListPicker();
  filterInput.focus();
}

// ── Service catalog + entity browse ──
//
// Wraps the catalog/describe HTTP path: profile dropdown population
// (loadProfiles), full-text search over the service catalog
// (loadService / searchServices / filterServices), service picking +
// resolution (pickService / resolveAndLoadService), and the sidebar
// renderers (renderServiceList / renderFavoritesOnlySidebar /
// renderEntityList). selectEntity drives the describe-panel round-trip
// when the user clicks an entity set.
//
// Circular pair with favorites.js (getFavorites/saveFavorites).
// ESM resolves the cycle because every reference is inside a function
// body, not top-level. All other imports flow downward — no circular
// back to app.js.

import { state } from './state.js';
import { invoke } from './vendor/tauri-core.js';
import { setErrorStatus, setStatus } from './status.js';
import { safeHtml, raw } from './html.js';
import {
  invalidateTabRequests,
  tabScope,
  timedInvoke,
  updateServicePathBar,
} from './api.js';
import { getActiveTab, renderTabBar, describeContextKey } from './tabs.js';
import {
  isBrowserAuthProfile,
  isOfflineProfile,
  updateProfileAuthUi,
  browserAuthMessage,
} from './auth.js';
import { getFavorites, saveFavorites } from './favorites.js';
import { renderAnnotationBadge } from './annotations.js';
import { clearDescribe, renderDescribe } from './describe.js';
import { clearQueryResultCache } from './resultCache.js';
import { closeNestedPanel } from './results.js';
import { hideStatsBar, resetQueryFields } from './executor.js';
import { showSapViewWarnings } from './query.js';

export async function loadProfiles() {
  try {
    const profiles = await invoke('get_profiles');
    state.profileMap = new Map(profiles.map(p => [p.name, p]));
    const select = document.getElementById('profileSelect');
    // Capture the previously-selected profile so we can restore it
    // after the rebuild. Without this, callers that refresh the list
    // after a state-changing operation (save offline, import EDMX)
    // would see the dropdown reset to "Select profile..." while
    // `state.currentProfile` still points at the prior name —
    // commands keep running against it but the UI doesn't reflect it.
    const previouslySelected = state.currentProfile;
    select.innerHTML = '<option value="">Select profile...</option>';
    for (const p of profiles) {
      const opt = document.createElement('option');
      opt.value = p.name;
      // Offline profiles get an `[OFFLINE]` badge and a different
      // secondary line (source profile if attributed, "imports"
      // otherwise). Connected profiles keep the existing `name —
      // host` shape so the picker is backward-compatible for users
      // who have no offline profiles yet.
      if (p.kind === 'offline') {
        const suffix = p.source_profile
          ? `from ${p.source_profile}`
          : 'imports';
        opt.textContent = `${p.name} [OFFLINE] — ${suffix}`;
      } else {
        const env = p.environment ? ` [${p.environment}]` : '';
        opt.textContent = `${p.name}${env} — ${p.base_url.replace('https://', '')}`;
      }
      select.appendChild(opt);
    }
    // Restore the active selection if the profile still exists in
    // the (possibly mutated) profile list. If it doesn't — e.g. the
    // user just deleted it — clear `state.currentProfile` and let
    // updateProfileAuthUi render the empty-selection state.
    if (previouslySelected && state.profileMap.has(previouslySelected)) {
      select.value = previouslySelected;
    } else if (previouslySelected) {
      state.currentProfile = null;
    }
    updateProfileAuthUi(select.value || state.currentProfile);
    renderTabBar(); // environment edges follow edited profiles
  } catch (e) {
    setStatus('Error loading profiles: ' + e);
  }
}

// The results area without results, and nothing left of the last ones: no
// stats bar, no row panel, no rows to copy or to restore with the tab.
export function resetResultsArea() {
  state.expandedDataStore = {};
  state.lastResultRows = null;
  clearQueryResultCache(getActiveTab());
  hideStatsBar();
  closeNestedPanel();
  document.getElementById('resultsArea').innerHTML = safeHtml`
    <div class="flex items-center justify-center h-full">
      <div class="text-center">
        <div class="text-ox-amber text-3xl mb-3 opacity-20">&#9670;</div>
        <div class="text-ox-dim text-xs leading-relaxed">
          Select a <span class="text-ox-text">profile</span> &middot; search for a <span class="text-ox-text">service</span> &middot; explore <span class="text-ox-text">entities</span>
        </div>
        <div class="text-ox-dim text-[11px] mt-4">
          No SAP system at hand?
          <button data-action="try-sample" class="text-ox-amber hover:text-ox-text underline underline-offset-2 transition-colors">Try the sample service</button>
        </div>
      </div>
    </div>`;
}

// The active tab leaves its entity set, because it moves to another service
// or profile or back to the service list. Whatever belongs to the entity set
// goes with it, on screen, on the tab and still on its way from SAP.
export function leaveEntitySet() {
  const tab = getActiveTab();
  invalidateTabRequests(tab, 'entity');
  state.currentEntitySet = null;
  if (tab) {
    tab.entitySet = null;
    tab._lastDescribeInfo = null;
    tab._lastDescribeContext = null;
  }
  document.getElementById('queryBar').classList.add('hidden');
  document.getElementById('historyPanel').classList.add('hidden');
  resetQueryFields();
  clearDescribe();
  showSapViewWarnings([]);
  resetResultsArea();
}

export async function loadService() {
  const input = document.getElementById('serviceInput').value.trim();
  if (!state.currentProfile) { setStatus('Select a profile first'); return; }
  // Only treat as a literal path when it starts with `/sap/`. SAP catalog
  // technical names in a customer namespace (e.g. `/NAMESPACE/SERVICE_NAME`)
  // also start with `/` but are NOT service paths — they need catalog
  // resolution like any bare name.
  if (isServicePath(input)) {
    await resolveAndLoadService(input);
  } else {
    await searchServices(input);
  }
}

// True when the given string looks like an SAP OData service path
// (`/sap/opu/odata/...`, `/sap/opu/odata4/...`), not a catalog entry name.
export function isServicePath(s) {
  return typeof s === 'string' && s.startsWith('/sap/');
}

// Detects "V4 catalog: ..." entries in the warnings list (or matching substring
// in error messages). The Rust side at crates/core/src/catalog.rs prefixes the
// per-version warning with literally "V4 catalog:" — matching on that prefix
// avoids over-triggering on unrelated mentions of "V4".
export function hasV4CatalogFailure(warningsOrText) {
  if (!warningsOrText) return false;
  if (Array.isArray(warningsOrText)) {
    return warningsOrText.some(w => typeof w === 'string' && w.includes('V4 catalog'));
  }
  return typeof warningsOrText === 'string' && warningsOrText.includes('V4 catalog');
}

function showServiceList(services, query, warnings) {
  const filtered = filterServices(services, query);
  renderServiceList(filtered, true, warnings);
  setStatus(`${filtered.length} service(s)${query ? ` matching '${query}'` : ''}`);
}

export async function searchServices(query) {
  if (!state.currentProfile) return;
  const tab = getActiveTab();

  if (tab && tab.cachedServices && tab.lastSearchQuery === (query || '')) {
    showServiceList(tab.cachedServices, query, tab.catalogWarnings);
    return;
  }

  setStatus(query ? `Searching '${query}'...` : 'Loading catalog...');
  const scope = tabScope('service');

  try {
    if (!state.cachedServices) {
      const response = await timedInvoke('get_services', {
        profileName: state.currentProfile,
        search: null,
        v4Only: false,
      });
      if (!scope.active()) return;
      // get_services now returns { services, warnings }. Old single-array
      // callers became this two-field shape so the V4 catalog warning (403
      // when /IWFND/CONFIG V4 SICF node is inactive — a common customer
      // config) can be surfaced as a paste-full-path hint.
      const services = response?.services ?? [];
      const warnings = response?.warnings ?? [];
      state.cachedServices = services;
      if (tab) {
        tab.cachedServices = services;
        tab.catalogWarnings = warnings;
      }
    }

    state.lastSearchQuery = query || '';
    if (tab) tab.lastSearchQuery = state.lastSearchQuery;

    showServiceList(state.cachedServices, query, tab ? tab.catalogWarnings : null);
  } catch (e) {
    if (!scope.active()) return;
    setErrorStatus(e);
    const message = isBrowserAuthProfile(state.currentProfile) ? browserAuthMessage(e) : String(e);
    resetResultsArea();
    const errArea = document.getElementById('resultsArea');
    if (hasV4CatalogFailure(String(e))) {
      // Both catalogs failed — Rust concatenated the warnings into the error
      // message. Render the same paste-full-path hint as the success path so
      // the user has an actionable next step instead of a red wall.
      errArea.innerHTML = safeHtml`
        <div class="p-4 space-y-3">
          <div class="text-ox-red text-sm whitespace-pre-wrap">${message}</div>
          ${raw(v4HintHtml())}
        </div>`;
    } else {
      errArea.innerHTML =
        safeHtml`<div class="p-4 text-ox-red text-sm whitespace-pre-wrap">${message}</div>`;
    }
  }
}

// Sidebar / results-area hint shown when the V4 ServiceGroups catalog is
// unreachable. /IWFND/CONFIG V4 SICF node is often inactive on customer
// systems even when V4 OData services themselves are reachable — pasting the
// full /sap/opu/odata4/... path bypasses the catalog entirely (see
// isServicePath + resolveAndLoadService).
function v4HintHtml() {
  return safeHtml`
    <div class="border border-ox-amber/40 bg-ox-amber/5 rounded-md p-3 text-[11px] leading-relaxed">
      <div class="text-ox-amber font-medium mb-1">V4 catalog unavailable</div>
      <div class="text-ox-dim">
        403 is typical when the <span class="font-mono text-ox-text">/IWFND/CONFIG</span> V4 node isn't active.
        V4 services themselves may still be reachable — paste the full path in the search box, e.g.
      </div>
      <div class="mt-1.5 font-mono text-[10px] text-ox-text break-all">
        /sap/opu/odata4/sap/&lt;group&gt;/srvd_a2x/sap/&lt;service&gt;/0001
      </div>
    </div>`;
}

// Sidebar-footer flavour of the same hint. Tighter padding so it sits cleanly
// below the (possibly long) service list.
function renderV4HintFooter(list) {
  const wrap = document.createElement('div');
  wrap.className = 'px-3 py-3 border-t border-ox-border/40';
  wrap.innerHTML = v4HintHtml();
  list.appendChild(wrap);
}

export function filterServices(services, query) {
  if (!query) return services;
  const q = query.toLowerCase();
  return services.filter(s =>
    s.technical_name.toLowerCase().includes(q) ||
    s.title.toLowerCase().includes(q) ||
    s.description.toLowerCase().includes(q)
  );
}

export function makeSvcItem(svc, starred) {
  const div = document.createElement('div');
  div.className = 'sidebar-item px-3 py-2 cursor-pointer';
  div.dataset.action = 'pick-service';
  div.dataset.svc = JSON.stringify(svc);
  const badgeClass = svc.version === 'V4' ? 'badge-v4' : 'badge-v2';
  // Offline buckets get a per-service delete affordance. For offline
  // profiles `technical_name` IS the offline service_id (the backend's
  // get_services maps it that way), so it doubles as the delete key.
  // Live catalogs never show this — deleting a row only makes sense
  // for locally-cached EDMX entries.
  const del = isOfflineProfile(state.currentProfile)
    ? safeHtml`<span class="svc-star" data-action="delete-offline-service" data-svc-id="${svc.technical_name}" title="Delete from offline library">✕</span>`
    : '';
  div.innerHTML = safeHtml`
    <div class="flex items-center gap-1.5">
      <span class="text-[9px] px-1 py-px rounded-sm font-mono ${badgeClass}">${svc.version || ''}</span>
      <span class="text-[13px] text-ox-text truncate font-mono flex-1">${svc.technical_name}</span>
      <span class="svc-star${starred ? ' starred' : ''}" data-action="toggle-favorite" data-svc-name="${svc.technical_name}">${starred ? '★' : '☆'}</span>${raw(del)}
    </div>
    <div class="text-[11px] text-ox-muted truncate mt-0.5 pl-7">${svc.title || svc.description || ''}</div>
  `;
  return div;
}

// Zero-network sidebar render for when a profile is selected and has favorites
// stored locally. Uses only the data captured in getFavorites — no catalog fetch.
export function renderFavoritesOnlySidebar(profile) {
  const favs = getFavorites(profile);
  const list = document.getElementById('entityList');
  document.getElementById('sidebarTitle').textContent = 'Services';
  document.getElementById('sidebarCount').textContent = String(favs.length);
  list.innerHTML = '';
  if (favs.length === 0) return;

  const hdr = document.createElement('div');
  hdr.className = 'px-3 py-1 text-[9px] uppercase tracking-widest text-ox-amber font-medium border-b border-ox-border/40';
  hdr.textContent = 'Favorites';
  list.appendChild(hdr);
  for (const svc of favs) list.appendChild(makeSvcItem(svc, true));

  const footer = document.createElement('div');
  footer.className = 'px-3 py-3 text-[10px] text-ox-dim text-center';
  footer.innerHTML = 'Click <span class="text-ox-text">Search</span> to browse all services';
  list.appendChild(footer);

  const tab = getActiveTab();
  if (tab) {
    tab._sidebarTitle = 'Services';
    tab._sidebarCount = String(favs.length);
    tab._sidebarHtml = list.innerHTML;
  }
}

export function renderServiceList(services, saveState = true, warnings = null) {
  const tab = getActiveTab();
  const profile = tab ? tab.profile : state.currentProfile;
  const showV4Hint = hasV4CatalogFailure(warnings ?? (tab ? tab.catalogWarnings : null));

  if (saveState) {
    // Also stops a service that is still loading from replacing the list.
    invalidateTabRequests(tab);
    leaveEntitySet();
    state.currentServicePath = null;
    if (tab) {
      tab.servicePath = null;
      tab.serviceVersion = null;
      tab.annotationSummary = null;
    }
    updateServicePathBar(tab);
    renderAnnotationBadge(null);
  }

  document.getElementById('sidebarTitle').textContent = 'Services';
  document.getElementById('sidebarCount').textContent = services.length;

  const list = document.getElementById('entityList');
  list.innerHTML = '';

  if (services.length === 0) {
    const empty = document.createElement('div');
    empty.className = 'px-4 py-8 text-center';
    empty.innerHTML = '<div class="text-ox-dim text-xs">No services found</div>';
    list.appendChild(empty);
    if (showV4Hint) renderV4HintFooter(list);
    if (tab) {
      tab._sidebarTitle = 'Services';
      tab._sidebarCount = '0';
      tab._sidebarHtml = list.innerHTML;
    }
    return;
  }

  const favs = profile ? getFavorites(profile) : [];
  const favNames = new Set(favs.map(f => f.technical_name));
  const favorites = services.filter(s => favNames.has(s.technical_name));
  const rest = services.filter(s => !favNames.has(s.technical_name));

  // Upgrade any legacy string-only favorites to full objects now that we have
  // the catalog data. Idempotent: re-saving stable objects is a no-op for the UI.
  if (profile && favorites.length > 0) {
    const byName = new Map(favorites.map(s => [s.technical_name, s]));
    const upgraded = favs.map(f => byName.get(f.technical_name) || f);
    saveFavorites(profile, upgraded);
  }

  if (favorites.length > 0) {
    const hdr = document.createElement('div');
    hdr.className = 'px-3 py-1 text-[9px] uppercase tracking-widest text-ox-amber font-medium border-b border-ox-border/40';
    hdr.textContent = 'Favorites';
    list.appendChild(hdr);
    for (const svc of favorites) list.appendChild(makeSvcItem(svc, true));

    const hdr2 = document.createElement('div');
    hdr2.className = 'px-3 py-1 text-[9px] uppercase tracking-widest text-ox-dim font-medium border-b border-ox-border/40 mt-1';
    hdr2.textContent = 'All Services';
    list.appendChild(hdr2);
  }
  for (const svc of rest) list.appendChild(makeSvcItem(svc, false));

  if (showV4Hint) renderV4HintFooter(list);

  // Persist sidebar HTML to tab
  if (tab) {
    tab._sidebarTitle = 'Services';
    tab._sidebarCount = String(services.length);
    tab._sidebarHtml = list.innerHTML;
  }
}

export async function pickService(svc) {
  document.getElementById('serviceInput').value = svc.technical_name;
  const tab = getActiveTab();
  if (tab) tab._serviceInput = svc.technical_name;

  if (svc.service_url) {
    let path = svc.service_url;
    if (path.startsWith('http://') || path.startsWith('https://')) {
      try { path = new URL(path).pathname; } catch { /* use as-is */ }
    }
    await resolveAndLoadService(path, svc.version);
  } else {
    await resolveAndLoadService(svc.technical_name, svc.version);
  }
}

export async function resolveAndLoadService(input, versionHint) {
  if (!state.currentProfile) return;
  setStatus(`Resolving '${input}'...`);
  const scope = tabScope('service');

  try {
    let path;
    if (isServicePath(input)) {
      path = input;
    } else {
      path = await timedInvoke('resolve_service', {
        profileName: state.currentProfile,
        service: input,
      });
      if (!scope.active()) return;
    }

    setStatus(`Loading entities...`);
    const response = await timedInvoke('get_entities', {
      profileName: state.currentProfile,
      servicePath: path,
    });
    if (!scope.active()) return;

    // The tab moves to the service now that it is loaded, and all at once:
    // until here, and if the load fails, the service it had stays usable.
    leaveEntitySet();
    const tab = getActiveTab();
    state.currentServicePath = path;
    if (tab) {
      tab.servicePath = path;
      // $metadata knows the version; a catalog entry only claims one. It
      // drives filter-literal syntax and the path badge.
      tab.serviceVersion = response.odata_version || versionHint || null;
      tab.title = path.split('/').filter(Boolean).pop() || path;
      renderTabBar();
    }
    updateServicePathBar(tab);

    // Drop SAP V4 system entities. The `SAP__` and `__` double-underscore
    // prefixes are reserved by the V4 framework for tooling-level entries
    // (`SAP__Messages`, `SAP__Currencies`, `SAP__UnitsOfMeasure`, ...) —
    // not part of the developer's data model. Filter at the source so
    // status text, sidebar count, and tab cache stay in sync.
    const entities = (response.entity_sets || [])
      .filter(es => !(es && typeof es.name === 'string' && (es.name.startsWith('SAP__') || es.name.startsWith('__'))));
    const summary = response.annotation_summary || { total: 0, by_namespace: {} };

    state.entitySets = entities;
    if (tab) {
      tab.entitySets = entities;
      tab.annotationSummary = summary;
    }
    renderEntityList(entities);
    renderAnnotationBadge(summary);
    setStatus(`${entities.length} entity set(s)`);
  } catch (e) {
    if (!scope.active()) return;
    setErrorStatus(e);
    const message = isBrowserAuthProfile(state.currentProfile) ? browserAuthMessage(e) : String(e);
    resetResultsArea();
    document.getElementById('resultsArea').innerHTML =
      safeHtml`<div class="p-4 text-ox-red text-sm whitespace-pre-wrap">${message}</div>`;
  }
}

export function renderEntityList(entities) {
  const list = document.getElementById('entityList');
  list.innerHTML = '';
  const tab = getActiveTab();

  document.getElementById('sidebarTitle').textContent = 'Entities';
  document.getElementById('sidebarCount').textContent = entities.length;

  // Back link
  const back = document.createElement('div');
  back.className = 'px-3 py-1.5 cursor-pointer text-[11px] text-ox-amber hover:text-ox-text border-b border-ox-border/50 transition-colors';
  back.innerHTML = '&larr; back to services';
  back.dataset.action = 'back-to-services';
  list.appendChild(back);

  for (const es of entities) {
    const div = document.createElement('div');
    div.className = 'sidebar-item px-3 py-2 cursor-pointer';
    div.dataset.action = 'select-entity';
    div.dataset.entityName = es.name;
    div.innerHTML = safeHtml`
      <div class="text-[13px] text-ox-text font-mono">${es.name}</div>
      <div class="text-[10px] text-ox-dim font-mono mt-0.5">${es.keys.join(', ')}</div>
    `;
    // Click handled by document-level delegation (data-action="select-entity")
    list.appendChild(div);
  }

  if (tab) {
    tab._sidebarTitle = 'Entities';
    tab._sidebarCount = String(entities.length);
    tab._sidebarHtml = list.innerHTML;
  }
}

export async function selectEntity(entitySetName, element) {
  document.querySelectorAll('.sidebar-item').forEach(el => el.classList.remove('active'));
  if (element) element.classList.add('active');

  state.currentEntitySet = entitySetName;
  const tab = getActiveTab();
  if (tab) {
    tab.entitySet = entitySetName;
    tab.title = entitySetName;
    renderTabBar();
  }

  document.getElementById('queryBar').classList.remove('hidden');
  document.getElementById('queryEntitySet').textContent = entitySetName;

  resetQueryFields();
  document.getElementById('historyPanel').classList.add('hidden');
  showSapViewWarnings([]);
  resetResultsArea();

  setStatus(`Describing ${entitySetName}...`);
  const scope = tabScope('entity');
  try {
    const info = await timedInvoke('describe_entity', {
      profileName: state.currentProfile,
      servicePath: state.currentServicePath,
      entitySet: entitySetName,
    });
    if (!scope.active()) return;
    if (tab) tab._lastDescribeContext = describeContextKey(tab);
    renderDescribe(info);
    setStatus(`${entitySetName} — ${info.properties.length} props, ${info.nav_properties.length} navs`);
  } catch (e) {
    if (!scope.active()) return;
    // The panel still shows the entity set described before.
    clearDescribe();
    setStatus('Error: ' + e);
  }
}

// ── Tauri IPC wrapper layer ──
//
// Wraps `invoke` with two cross-cutting concerns:
//   1. Spinner + elapsed-ms status. Every command toggles the global
//      spinner; commands that touch the network also surface the round-
//      trip time in the status bar.
//   2. Tab correlation. SAP requests can take seconds. If the user
//      switches tabs mid-flight, DOM writes intended for the origin tab
//      would land in whichever tab happens to be active when the await
//      resumes. `tabScope()` snapshots the origin tab id so callers can
//      bail out via `if (!scope.active()) return;` and re-trigger the
//      action (via the tab's cached state) when the user comes back.
//      `timedInvoke()` hands the trace to the *originating* tab, so its
//      trace inspector is right even after the user has moved on.
//
// All imports flow downward — no circular back to app.js.

import { invoke } from './vendor/tauri-core.js';
import { state } from './state.js';
import { setTime, showSpinner, hideSpinner } from './status.js';
import { getActiveTab, getTab } from './tabs.js';
import { updateFavPathStar } from './favorites.js';
import {
  ensureTraceSelection,
  renderTraceSummary,
  renderTraceInspector,
} from './trace.js';

// Request context levels, outermost first. A tab switch is not the only
// way a response goes stale: within one tab, a newer request at the same
// level (re-run with a narrower filter) or a context change above it
// (another entity set, a pasted service path, another profile) must win
// over a slower older response. Starting work at a level bumps that
// level's generation and every inner one; `scope.active()` is false once
// the generation it captured has moved on.
//   service — catalog search and service load (they replace each other)
//   entity  — describe
//   query   — run_query
//   nav     — related rows of one result row
const REQUEST_LEVELS = ['service', 'entity', 'query', 'nav'];

function bumpGenerations(tab, level) {
  if (!tab._requestGen) tab._requestGen = {};
  const from = REQUEST_LEVELS.indexOf(level);
  for (const l of REQUEST_LEVELS.slice(from < 0 ? 0 : from)) {
    tab._requestGen[l] = (tab._requestGen[l] || 0) + 1;
  }
  return tab._requestGen[level];
}

export function tabScope(level) {
  const originTabId = state.activeTabId;
  const tab = getTab(originTabId);
  const gen = level && tab ? bumpGenerations(tab, level) : null;
  return {
    originTabId,
    active: () =>
      state.activeTabId === originTabId &&
      (gen === null || tab._requestGen[level] === gen),
  };
}

// Make the tab's in-flight requests stale, from `level` inwards: all of
// them on a profile switch, describe and inner on a service switch.
export function invalidateTabRequests(tab, level = REQUEST_LEVELS[0]) {
  if (tab) bumpGenerations(tab, level);
}

let traceSeq = 0;

// Applies a command's HTTP trace to the tab that sent it. The trace is
// dropped when the tab has moved to another profile meanwhile, or when a
// command sent later has already delivered its own.
function traceReceiver() {
  const tab = getActiveTab();
  const profile = tab?.profile;
  const seq = ++traceSeq;
  return trace => {
    if (!tab || tab.profile !== profile || seq < (tab._traceSeq || 0)) return;
    tab._traceSeq = seq;
    applyTraceToTab(tab.id, trace);
  };
}

export async function timedInvoke(cmd, args) {
  showSpinner();
  const start = performance.now();
  const receiveTrace = traceReceiver();
  try {
    const result = await invoke(cmd, args);
    setTime(Math.round(performance.now() - start));
    // Commands that touch the network return { data, trace }. Legacy commands
    // still return their value directly.
    if (result && typeof result === 'object' && 'data' in result && Array.isArray(result.trace)) {
      receiveTrace(result.trace);
      return result.data;
    }
    return result;
  } catch (err) {
    // Network commands serialize errors as { message, trace } — apply the trace
    // and re-throw the plain message so callers keep the string-based API.
    if (err && typeof err === 'object' && 'message' in err && Array.isArray(err.trace)) {
      receiveTrace(err.trace);
      throw err.message;
    }
    throw err;
  } finally {
    hideSpinner();
  }
}

// The same command once per user, at the same time. `calls` = [{ user, args }]
// with the user's display name. Never throws: returns one answer per call,
// in that order, { data, elapsed } or { error, elapsed }. The tab's trace
// holds the requests of all of them, each entry with its `user`.
export async function invokePerUser(cmd, calls) {
  showSpinner();
  const start = performance.now();
  const receiveTrace = traceReceiver();
  const answers = await Promise.all(calls.map(async ({ user, args }) => {
    const sent = performance.now();
    const answer = (result, trace) => ({
      ...result,
      elapsed: Math.round(performance.now() - sent),
      trace: (trace || []).map(entry => ({ ...entry, user })),
    });
    try {
      const { data, trace } = await invoke(cmd, args);
      return answer({ data }, trace);
    } catch (err) {
      const isCommandError = err && typeof err === 'object' && 'message' in err;
      return answer({ error: isCommandError ? err.message : String(err) }, isCommandError ? err.trace : []);
    }
  }));
  hideSpinner();
  setTime(Math.round(performance.now() - start));
  // Every client numbers its requests from 1.
  receiveTrace(answers.flatMap(a => a.trace).map((entry, i) => ({ ...entry, id: i + 1 })));
  return answers.map(({ trace, ...answer }) => answer);
}

function applyTraceToTab(tabId, trace) {
  const tab = getTab(tabId);
  if (!tab) return;
  tab.httpTraceEntries = Array.isArray(trace) ? trace : [];
  if (!tab.httpTraceEntries.some(entry => entry.id === tab.selectedTraceId)) {
    tab.selectedTraceId = null;
  }
  ensureTraceSelection(tab);
  if (tab.id === state.activeTabId) {
    renderTraceSummary(tab);
    if (tab._traceVisible) {
      renderTraceInspector(tab);
    }
  }
}

export function updateServicePathBar(tab) {
  const bar = document.getElementById('servicePathBar');
  if (tab && tab.servicePath) {
    document.getElementById('servicePathText').textContent = tab.servicePath;
    const verEl = document.getElementById('servicePathVersion');
    if (tab.serviceVersion) {
      verEl.textContent = tab.serviceVersion;
      verEl.className = 'text-[10px] px-1 py-px rounded-sm font-mono ' +
        (tab.serviceVersion === 'V4' ? 'badge-v4' : 'badge-v2');
      verEl.style.display = '';
    } else {
      verEl.style.display = 'none';
    }
    bar.classList.add('visible');
    // Offline buckets list all their services anyway — no star there.
    const offline = state.profileMap && state.profileMap.get(tab.profile)?.kind === 'offline';
    document.getElementById('btnFavPath').classList.toggle('hidden', !!offline);
    updateFavPathStar(tab);
  } else {
    bar.classList.remove('visible');
  }
}

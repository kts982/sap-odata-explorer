// ── Per-tab query result cache ──
//
// Results rendering depends on global display preferences such as SAP View,
// so cached DOM HTML can go stale when a tab is restored. Keep the raw query
// payload instead and let tabs.js re-render it against the current settings.

// `runAs`: the "Run as" user the rows were read as (null = the profile's
// user). Kept with the rows, because the tab's user can change after.
// `page`: where the rows sit when they were reached with prev / next
// (see pagingInfo in format.js).
export function cacheQueryResult(tab, data, params, elapsedMs, asJson, runAs = null, page = null) {
  if (!tab) return;
  tab._comparison = null;
  tab._lastQueryData = data;
  tab._lastQueryRunAs = runAs || null;
  tab._lastQueryParams = params ? { ...params } : null;
  tab._lastQueryPage = page;
  tab._lastQueryElapsed = elapsedMs || 0;
  tab._lastQueryAsJson = asJson === true;
  tab._resultsHtml = undefined;
}

export function clearQueryResultCache(tab) {
  if (!tab) return;
  tab._comparison = null;
  tab._lastQueryData = undefined;
  tab._lastQueryParams = undefined;
  tab._lastQueryPage = undefined;
  tab._lastQueryElapsed = undefined;
  tab._lastQueryAsJson = undefined;
  tab._lastQueryRunAs = undefined;
  tab._resultsHtml = undefined;
  tab._expandedDataStore = {};
  tab._lastResultRows = null;
}

export function hasCachedQueryResult(tab) {
  return !!tab && tab._lastQueryData !== undefined;
}

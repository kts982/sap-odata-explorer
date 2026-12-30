#!/usr/bin/env node
// Desktop frontend behaviour when the user switches tab, service or
// profile, and what the query bar turns into. Runs the real app.js
// against the stand-ins in scripts/lib/app-harness.mjs.
//
// The common thread is trust in what is on screen: an answer must never
// show up under another tab, service or user than the one it was read for,
// and a request must never be sent with something other than what the
// query bar shows.
//
// Run locally:
//   node scripts/test-app-state.mjs
// Exits 0 on pass, 1 on any assertion failure.

import assert from 'node:assert/strict';
import {
  backend, clipboard, click, clickAction, closeNested, deferred, el, isHidden, nestedPanel, settle, srcUrl, startApp,
} from './lib/app-harness.mjs';

const { state } = await import(srcUrl('state.js'));
const { getActiveTab } = await import(srcUrl('tabs.js'));

const V4 = '/sap/opu/odata4/sap/zorders/srvd/sap/zorders/0001';
const V4_OTHER = '/sap/opu/odata4/sap/zplants/srvd/sap/zplants/0001';
const V2 = '/sap/opu/odata/sap/ZORDERS_SRV';

const SETS = { [V4]: ['Orders', 'Items'], [V4_OTHER]: ['Plants'], [V2]: ['Orders'] };
const F4_REFERENCE = "../../../../srvd_f4/sap/i_plantvh/0001;ps='x';va='y'/$metadata";

const DESCRIBE = {
  name: 'Order',
  keys: ['ID'],
  properties: [
    { name: 'ID', edm_type: 'Edm.String' },
    { name: 'Name', edm_type: 'Edm.String' },
    { name: 'Plant', edm_type: 'Edm.String', required_in_filter: true, value_list_references: [F4_REFERENCE] },
  ],
  nav_properties: [{ name: '_Items', target_type: 'Item', multiplicity: '*' }],
};

const trace = (...urls) => urls.map((url, i) => ({
  id: i + 1, method: 'GET', url, request_headers: [], request_body_preview: null, status: 200,
  response_headers: [], response_body_preview: null, duration_ms: 1, redirect_location: null, error: null,
}));
const answer = (data, ...urls) => ({ data, trace: trace(...urls) });
const v4Rows = (rows, extra = {}) => ({ '@odata.context': '$metadata#Orders', ...extra, value: rows });
const v2Rows = (rows, extra = {}) => ({ d: { results: rows, ...extra } });
const orders = (n, prefix = 'O') => Array.from({ length: n }, (_, i) => ({ ID: `${prefix}${i + 1}`, Name: `Order ${prefix}${i + 1}` }));

function defaultBackend() {
  backend.calls = [];
  backend.on = {
    app_info: () => ({ version: '0.0.0' }),
    get_profiles: () => ['DEV', 'QAS'].map(name => ({
      name, kind: 'connected', base_url: `https://${name.toLowerCase()}.example`, client: '100', language: 'EN',
      auth_mode: 'basic', username: 'DEVELOPER', aliases: [],
    })),
    get_services: () => answer({
      services: [{ technical_name: 'ZORDERS_SRV', title: 'Orders', description: '', version: 'V2', service_url: V2 }],
      warnings: [],
    }),
    get_entities: ({ servicePath }) => answer({
      entity_sets: (SETS[servicePath] || []).map(name => ({ name, entity_type: name, keys: ['ID'] })),
      annotation_summary: { total: 0, by_namespace: {} },
      odata_version: servicePath.includes('/odata4/') ? 'V4' : 'V2',
    }, `${servicePath}/$metadata`),
    describe_entity: () => answer(DESCRIBE),
    run_query: () => answer(v4Rows(orders(2))),
  };
}

// A fresh tab with the given profile / service / entity set open.
async function open({ profile = 'DEV', service = V4, entity = 'Orders' } = {}) {
  await click('btnAddTab');
  await selectProfile(profile);
  if (service) await loadPath(service);
  if (entity) await clickAction('select-entity', { entityName: entity });
  return getActiveTab();
}
async function selectProfile(name) {
  el('profileSelect').value = name;
  el('profileSelect').dispatch('change');
  await settle();
}
async function loadPath(path) {
  el('serviceInput').value = path;
  await click('btnSearch');
}
const switchTo = tab => clickAction('switch-tab', { tabId: tab.id });
const lastQuery = () => backend.argsOf('run_query').at(-1);
const results = () => el('resultsArea').textContent;
const status = () => el('statusText').textContent;

const tests = [];
const test = (name, fn) => tests.push({ name, fn });

// ── Answers that arrive after the user moved on ──

test('row navigation: a late answer does not appear in another tab', async () => {
  const a = await open();
  await click('btnRun');
  const late = deferred();
  backend.on.run_query = () => late.promise;
  await clickAction('row-nav', { key: 'row_0', nav: '_Items' });
  await open({ profile: 'QAS', service: V4_OTHER, entity: 'Plants' });
  const before = status();
  late.resolve(answer(v4Rows([{ ItemID: 'late' }])));
  await settle();
  assert.equal(nestedPanel(), null);
  assert.equal(status(), before);
  assert.ok(!Object.keys(state.expandedDataStore).some(k => k.includes('__nav_')), 'stored in the wrong tab');
  await switchTo(a);
});

test('row navigation: the answer shows under the entity it was read for', async () => {
  await open();
  await click('btnRun');
  backend.on.run_query = () => answer(v4Rows([{ ItemID: 'I1' }]));
  await clickAction('row-nav', { key: 'row_1', nav: '_Items' });
  assert.match(nestedPanel(), /Orders\(ID='O2'\)\/_Items/);
  assert.match(nestedPanel(), /I1/);
  assert.equal(lastQuery().params.navigation, '_Items');
});

test('row navigation: a slow first link does not replace the second', async () => {
  await open();
  await click('btnRun');
  const slow = deferred();
  backend.on.run_query = ({ params }) => (params.key.includes('O1') ? slow.promise : answer(v4Rows([{ ItemID: 'second' }])));
  await clickAction('row-nav', { key: 'row_0', nav: '_Items' });
  await clickAction('row-nav', { key: 'row_1', nav: '_Items' });
  slow.resolve(answer(v4Rows([{ ItemID: 'first' }])));
  await settle();
  assert.match(nestedPanel(), /second/);
});

test('row navigation: a relation without an entity', async () => {
  await open();
  await click('btnRun');
  backend.on.run_query = () => answer(null);
  await clickAction('row-nav', { key: 'row_0', nav: '_Items' });
  assert.equal(status(), '_Items: 0 row(s)');
  assert.equal(nestedPanel(), null);
});

test('status bar: a request left behind does not keep saying it is loading', async () => {
  const a = await open();
  backend.on.run_query = () => deferred().promise;
  await click('btnRun');
  assert.match(status(), /^Querying/);
  await click('btnAddTab');
  assert.equal(status(), 'Ready');
  await switchTo(a);
  assert.equal(status(), 'Ready');
  await loadPath('');
  await click('btnSearch');
  await clickAction('pick-service', { svc: JSON.stringify({ technical_name: 'ZORDERS_SRV', version: 'V2', service_url: V2 }) });
  await clickAction('back-to-services');
  assert.equal(status(), '1 service(s)');
});

test('row panel: closes on a tab switch and when new rows replace its row', async () => {
  // Its links address rows by position, so left open it would read a row
  // of the other tab / the new result.
  const a = await open();
  await click('btnRun');
  await clickAction('row-detail', { key: 'row_0' });
  assert.ok(nestedPanel(), 'panel opened');
  await open({ entity: null });
  assert.equal(nestedPanel(), null, 'after a tab switch');
  await switchTo(a);
  await clickAction('row-detail', { key: 'row_0' });
  await click('btnRun');
  assert.equal(nestedPanel(), null, 'after a new run');
  await clickAction('row-detail', { key: 'row_0' });
  await selectProfile('QAS');
  assert.equal(nestedPanel(), null, 'after a profile switch');
});

test('HTTP trace: a late answer of the previous profile is dropped', async () => {
  const tab = await open();
  const late = deferred();
  backend.on.run_query = () => late.promise;
  await click('btnRun');
  await selectProfile('QAS');
  late.resolve(answer(v4Rows(orders(1)), 'https://dev.example/late'));
  await settle();
  assert.deepEqual(tab.httpTraceEntries, []);
});

test('HTTP trace: a slow older request does not replace the newer trace', async () => {
  const tab = await open();
  const slow = deferred();
  backend.on.run_query = () => slow.promise;
  await click('btnRun');
  backend.on.run_query = () => answer(v4Rows(orders(1)), 'https://dev.example/newer');
  await click('btnRun');
  slow.resolve(answer(v4Rows(orders(1)), 'https://dev.example/older'));
  await settle();
  assert.deepEqual(tab.httpTraceEntries.map(e => e.url), ['https://dev.example/newer']);
});

test('HTTP trace: a request finishing in the background still updates its own tab', async () => {
  const a = await open();
  const late = deferred();
  backend.on.run_query = () => late.promise;
  await click('btnRun');
  await open({ entity: null });
  late.resolve(answer(v4Rows(orders(1)), 'https://dev.example/a'));
  await settle();
  assert.deepEqual(a.httpTraceEntries.map(e => e.url), ['https://dev.example/a']);
});

// ── Service and entity set belong together ──

test('service switch: the previous entity set and its query are gone', async () => {
  const tab = await open();
  el('qFilter').value = "Plant eq '1000'";
  await click('btnRun');
  await loadPath(V4_OTHER);
  assert.equal(state.currentServicePath, V4_OTHER);
  assert.equal(state.currentEntitySet, null);
  assert.equal(tab.entitySet, null);
  assert.ok(isHidden('queryBar'), 'query bar hidden');
  assert.ok(isHidden('describePanel'), 'describe panel hidden');
  assert.ok(isHidden('statsBar'), 'stats bar hidden');
  const sent = backend.argsOf('run_query').length;
  await click('btnRun');
  assert.equal(backend.argsOf('run_query').length, sent, 'nothing sent');
});

test('service switch: a failed load leaves the tab on its service', async () => {
  const tab = await open();
  backend.on.get_entities = () => Promise.reject({ message: 'Metadata error: server returned 404', trace: [] });
  await loadPath('/sap/opu/odata/sap/TYPO_SRV');
  assert.match(results(), /404/);
  assert.equal(state.currentServicePath, V4);
  assert.equal(tab.servicePath, V4);
  assert.equal(state.currentEntitySet, 'Orders');
  await click('btnRun');
  assert.equal(lastQuery().servicePath, V4);
  assert.equal(lastQuery().params.entity_set, 'Orders');
});

test('service switch: a query started while the service loads does not render', async () => {
  await open();
  const load = deferred();
  const query = deferred();
  backend.on.get_entities = () => load.promise;
  backend.on.run_query = () => query.promise;
  el('serviceInput').value = V4_OTHER;
  el('btnSearch').click();
  await settle();
  await click('btnRun');
  load.resolve(answer({ entity_sets: [{ name: 'Plants' }], annotation_summary: null, odata_version: 'V4' }));
  await settle();
  query.resolve(answer(v4Rows(orders(3, 'STALE'))));
  await settle();
  assert.doesNotMatch(results(), /STALE/);
});

test('entity set that cannot be described: the previous description is gone', async () => {
  await open();
  assert.ok(!isHidden('describePanel'));
  backend.on.describe_entity = () => Promise.reject({ message: 'Describe error', trace: [] });
  await clickAction('select-entity', { entityName: 'Items' });
  assert.ok(isHidden('describePanel'));
  assert.equal(state.currentEntitySet, 'Items');
});

test('SAP View: warnings and the readiness badge stay with their tab', async () => {
  backend.on.describe_entity = () => answer({
    ...DESCRIBE, fiori_readiness: [{ severity: 'miss', code: 'x', message: 'x', category: 'fields' }],
  });
  state.sapViewEnabled = true;
  try {
    const a = await open();
    await click('btnRun');
    assert.ok(!isHidden('sapViewWarnings') && !isHidden('fioriReadinessBadge'), 'shown in the first tab');
    await open({ entity: null });
    assert.ok(isHidden('sapViewWarnings'), 'warnings');
    assert.ok(isHidden('fioriReadinessBadge'), 'badge');
    await switchTo(a);
    assert.ok(!isHidden('fioriReadinessBadge'), 'badge back');
  } finally {
    state.sapViewEnabled = false;
  }
});

test('a description closed by the user stays closed after a tab switch', async () => {
  const a = await open();
  await click('btnCloseDescribe');
  await open();
  assert.ok(!isHidden('describePanel'));
  await switchTo(a);
  assert.ok(isHidden('describePanel'));
});

test('removing the profile leaves nothing of it in the tab', async () => {
  const tab = await open();
  await click('btnRun');
  const all = await backend.on.get_profiles();
  backend.on.remove_profile = () => 'Removed DEV';
  backend.on.get_profiles = () => all.filter(p => p.name !== 'DEV');
  await click('btnRemoveProfile');
  assert.deepEqual([tab.profile, tab.servicePath, tab.entitySet], [null, null, null]);
  assert.ok(isHidden('queryBar') && isHidden('describePanel') && isHidden('statsBar'));
  assert.equal(status(), 'Removed DEV');
});

test('back to services: a query still running does not render over the list', async () => {
  await open({ service: null, entity: null });
  await loadPath('');
  await clickAction('pick-service', { svc: JSON.stringify({ technical_name: 'ZORDERS_SRV', version: 'V2', service_url: V2 }) });
  await clickAction('select-entity', { entityName: 'Orders' });
  const query = deferred();
  backend.on.run_query = () => query.promise;
  await click('btnRun');
  await clickAction('back-to-services');
  assert.equal(state.currentEntitySet, null);
  query.resolve(answer(v2Rows(orders(3, 'STALE'))));
  await settle();
  assert.doesNotMatch(results(), /STALE/);
});

// ── The query bar is sent as it reads ──

test('$top=0 is sent, and the total is shown although there are no rows', async () => {
  await open();
  el('qTop').value = '0';
  el('qCount').checked = true;
  backend.on.run_query = () => answer(v4Rows([], { '@odata.count': 728 }));
  await click('btnRun');
  assert.equal(lastQuery().params.top, 0);
  assert.equal(lastQuery().params.count, true);
  assert.match(results(), /728/);
});

test('an empty $top is sent as no $top', async () => {
  await open();
  el('qTop').value = '';
  await click('btnRun');
  assert.equal(lastQuery().params.top, null);
});

test('$top / $skip that are no whole number stop the query', async () => {
  await open();
  const sent = backend.argsOf('run_query').length;
  for (const [id, value] of [['qTop', '-5'], ['qTop', '1.5'], ['qSkip', '-1']]) {
    el('qTop').value = '20';
    el('qSkip').value = '';
    el(id).value = value;
    await click('btnRun');
    assert.equal(backend.argsOf('run_query').length, sent, `${id}=${value} was sent`);
    assert.match(status(), id === 'qTop' ? /\$top/ : /\$skip/);
  }
  // A read by key sends neither.
  el('qKey').value = 'O1';
  await click('btnRun');
  assert.equal(lastQuery().params.key, "'O1'");
});

test('the count box belongs to its tab', async () => {
  const a = await open();
  el('qCount').checked = true;
  const b = await open();
  assert.equal(el('qCount').checked, false, 'new tab');
  await switchTo(a);
  assert.equal(el('qCount').checked, true, 'back in the first tab');
  await switchTo(b);
  assert.equal(el('qCount').checked, false, 'back in the second tab');
});

test('history replays a query without $top as it ran', async () => {
  await open();
  el('qTop').value = '';
  await click('btnRun');
  el('qTop').value = '20';
  await clickAction('replay-history', { idx: 0 });
  assert.equal(el('qTop').value, '');
  assert.equal(lastQuery().params.top, null);
});

test('history replays $top=0', async () => {
  await open();
  el('qTop').value = '0';
  await click('btnRun');
  el('qTop').value = '20';
  await clickAction('replay-history', { idx: 0 });
  assert.equal(lastQuery().params.top, 0);
});

test('copy URL and copy CLI carry the count', async () => {
  await open();
  el('qCount').checked = true;
  await click('btnCopyUrl');
  assert.equal(clipboard.text, `${V4}/Orders?$top=20&$count=true`);
  await click('btnCopyCli');
  assert.match(clipboard.text, / run Orders --top 20 --count$/);
  await open({ service: V2 });
  el('qCount').checked = true;
  await click('btnCopyUrl');
  assert.equal(clipboard.text, `${V2}/Orders?$top=20&$inlinecount=allpages`);
  el('qKey').value = 'O1';
  await click('btnCopyCli');
  assert.doesNotMatch(clipboard.text, /--count/, 'not with a key');
});

test('SAP View warnings ignore property names inside a text value', async () => {
  await open();
  state.sapViewEnabled = true;
  try {
    el('qFilter').value = "Name eq 'Plant'";
    await click('btnRun');
    assert.match(el('sapViewWarningsList').textContent, /'Plant' requires a filter/);
    assert.ok(!isHidden('sapViewWarnings'));
    el('qFilter').value = "Name eq 'it''s Plant' and Plant eq '1000'";
    await click('btnRun');
    assert.ok(isHidden('sapViewWarnings'));
  } finally {
    state.sapViewEnabled = false;
  }
});

// ── Paging ──

const range = () => el('statRange').textContent;

test('paging: a server that caps the page without a next link loses no rows', async () => {
  await open({ service: V2 });
  backend.on.run_query = ({ params }) => answer(v2Rows(orders(10, `S${params.skip || 0}_`), { __count: '60' }));
  await click('btnRun');
  assert.equal(range(), 'rows 1–10 of 60');
  await click('btnPageNext');
  assert.equal(lastQuery().params.skip, 10);
  assert.equal(range(), 'rows 11–20 of 60');
  await click('btnPageNext');
  assert.equal(lastQuery().params.skip, 20);
  await click('btnPagePrev');
  assert.equal(lastQuery().params.skip, 10, 'back to the page before, not past it');
  await click('btnPagePrev');
  assert.equal(lastQuery().params.skip, null);
  assert.equal(range(), 'rows 1–10 of 60');
  assert.ok(el('btnPagePrev').disabled);
});

test('paging: tokens that are no row number keep the range and Prev', async () => {
  await open({ service: V2 });
  const next = { none: 'AA', AA: 'BB', BB: null };
  backend.on.run_query = ({ params }) => {
    const token = next[params.skiptoken || 'none'];
    return answer(v2Rows(orders(10), { __count: '25', ...(token ? { __next: `${V2}/Orders?$skiptoken=${token}` } : {}) }));
  };
  await click('btnRun');
  await click('btnPageNext');
  assert.equal(lastQuery().params.skiptoken, 'AA');
  assert.equal(range(), 'rows 11–20 of 25');
  await click('btnPageNext');
  assert.equal(lastQuery().params.skiptoken, 'BB');
  assert.equal(el('btnPagePrev').disabled, false);
  await click('btnPagePrev');
  assert.equal(lastQuery().params.skiptoken, 'AA');
  assert.equal(range(), 'rows 11–20 of 25');
});

test('paging: past the last row there is a way back', async () => {
  // Without a count, a full page looks as if more rows follow.
  await open({ service: V2 });
  backend.on.run_query = ({ params }) => answer(v2Rows(params.skip ? [] : orders(20)));
  await click('btnRun');
  await click('btnPageNext');
  assert.match(results(), /No results/);
  assert.ok(!isHidden('statsBar'));
  assert.equal(range(), 'no rows after 20');
  assert.ok(el('btnPageNext').disabled);
  await click('btnPagePrev');
  assert.equal(range(), 'rows 1–20');
});

test('paging: the position survives a tab switch and ends with a new run', async () => {
  const a = await open({ service: V2 });
  backend.on.run_query = ({ params }) => answer(v2Rows(orders(10), {
    __count: '60', ...(params.skiptoken ? {} : { __next: `${V2}/Orders?$skiptoken=XY` }),
  }));
  await click('btnRun');
  await click('btnPageNext');
  await open({ entity: null });
  await switchTo(a);
  assert.equal(range(), 'rows 11–20 of 60');
  assert.equal(el('btnPagePrev').disabled, false);
  await click('btnRun');
  assert.equal(range(), 'rows 1–10 of 60');
  assert.ok(el('btnPagePrev').disabled);
});

// ── Value help and annotation inspector ──

const f4 = collection => answer({
  resolved_service_path: `/sap/f4/${collection}`,
  value_list: {
    collection_path: collection, label: collection, search_supported: false,
    parameters: [{ kind: 'inout', local_property: 'Plant', value_list_property: 'Plant' }],
  },
});

test('value help: a mapping resolved on one system is not reused on another', async () => {
  backend.on.resolve_value_list_reference = ({ profileName }) => f4(`${profileName}Plants`);
  await open({ profile: 'DEV' });
  await clickAction('value-list', { prop: 'Plant' });
  assert.equal(el('vlSubtitle').textContent, 'DEVPlants');
  await clickAction('value-list', { prop: 'Plant' });
  assert.equal(backend.argsOf('resolve_value_list_reference').length, 1, 'resolved once per system');
  await open({ profile: 'QAS' });
  await clickAction('value-list', { prop: 'Plant' });
  assert.equal(el('vlSubtitle').textContent, 'QASPlants');
  await click('btnVlClose');
});

test('value help: rows of a picker closed meanwhile are dropped', async () => {
  backend.on.resolve_value_list_reference = ({ profileName }) => f4(`${profileName}Plants`);
  await open();
  await clickAction('value-list', { prop: 'Plant' });
  const late = deferred();
  backend.on.run_query = () => late.promise;
  await click('btnVlFetch');
  await click('btnVlClose');
  await clickAction('value-list', { prop: 'Plant' });
  late.resolve(answer(v4Rows([{ Plant: 'STALE' }])));
  await settle();
  assert.doesNotMatch(el('vlResults').textContent, /STALE/);
  el('qFilter').value = '';
  await clickAction('vl-pick', { row: 0 });
  assert.equal(el('qFilter').value, '', 'a stale row can be picked');
  await click('btnVlClose');
});

test('value help: closing the picker while its reference resolves', async () => {
  const late = deferred();
  backend.on.resolve_value_list_reference = () => late.promise;
  await open();
  await clickAction('value-list', { prop: 'Plant' });
  await click('btnVlClose');
  late.resolve(f4('Late'));
  await settle();
  assert.ok(isHidden('valueListModal'));
  assert.notEqual(el('vlSubtitle').textContent, 'Late');
});

test('annotation inspector: a slow answer does not replace the current service', async () => {
  const slow = deferred();
  const annotation = target => ({ namespace: 'UI', term: 'UI.LineItem', target, value: null, qualifier: null });
  backend.on.get_annotations = ({ servicePath }) => (servicePath === V4 ? slow.promise : answer([annotation('PlantsTarget')]));
  await open({ entity: null });
  await click('annotationBadge');
  await click('btnAiClose');
  await loadPath(V4_OTHER);
  await click('annotationBadge');
  slow.resolve(answer([annotation('OrdersTarget')]));
  await settle();
  assert.match(el('aiResults').textContent, /PlantsTarget/);
  assert.doesNotMatch(el('aiResults').textContent, /OrdersTarget/);
  await click('btnAiClose');
});

// ── Run ──

let failures = 0;
process.on('unhandledRejection', e => {
  failures++;
  console.log(`FAIL  unhandled rejection: ${e?.stack || e}`);
});
defaultBackend();
await startApp();
for (const { name, fn } of tests) {
  defaultBackend();
  localStorage.clear();
  closeNested();
  try {
    await fn();
    console.log(`ok    ${name}`);
  } catch (e) {
    failures++;
    console.log(`FAIL  ${name}\n      ${String(e.message || e).split('\n').join('\n      ')}`);
    if (!(e instanceof assert.AssertionError)) console.log(e.stack);
  }
}
if (failures) {
  console.log(`\n${failures} of ${tests.length} test(s) failed`);
  process.exit(1);
}
console.log(`\nok: ${tests.length} frontend behaviour tests`);
process.exit(0);

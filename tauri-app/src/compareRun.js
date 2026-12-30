// ── Running one query as two users ──
//
// `runComparison` is what Run does while the tab compares (`tab.compare`,
// set in runAs.js). It sends the query once per user, at the same time, and
// leaves the outcome on the tab as `tab._comparison`:
//
//   users   — { a, b }, each { user, label }: who the rows were read as,
//             whatever the tab is set to by now
//   params  — the request parameters both got
//   sides   — { a, b }, each
//               { data, rows, total, elapsed }          an answer, or
//               { error, problem, elapsed }             no answer; `problem`
//                 when it is about the user's password (parseRunAsError)
//   keys, typeByName, version — how to address a row
//   result  — compareRows() of the two, null unless both answered
//   show    — which rows the grid shows: all | same | different | a | b
//   note    — what the last check could not settle, or null
//
// compare.js decides what belongs together, compareView.js shows it.
//
// A refused logon is sent once: the two users have a request each, the
// backend discards the password SAP refused, and only that user's request
// goes out again once there is a new one.

import { state } from './state.js';
import { setStatus } from './status.js';
import { tabScope, invokePerUser } from './api.js';
import { getActiveTab, currentDescribeInfo } from './tabs.js';
import { closeNestedPanel, extractRows } from './results.js';
import { clearQueryResultCache } from './resultCache.js';
import { addToHistory } from './history.js';
import { browserAuthMessage, isBrowserAuthProfile } from './auth.js';
import { extractTotalCount, nextLinkPosition, parseRunAsError, serviceODataVersion } from './format.js';
import { askRunAsPassword, comparedUsers, currentCompare, refusedPasswordNote, sameLogon } from './runAs.js';
import { executeQuery } from './executor.js';
import { answerIsComplete, compareRows, isOpen, judgeByKey, keyFilterParams, keyFilters } from './compare.js';
import { comparisonSummary, renderComparison } from './compareView.js';

// One click on "check" asks for this many requests per user at most.
const MAX_CHECK_REQUESTS = 5;

export async function runComparison(params) {
  const tab = getActiveTab();
  const [a, b] = comparedUsers(tab);
  const info = currentDescribeInfo(tab);
  const run = {
    users: { a, b },
    params,
    sides: { a: null, b: null },
    keys: info?.keys || state.entitySets.find(s => s.name === params.entity_set)?.keys || [],
    typeByName: info ? Object.fromEntries((info.properties || []).map(p => [p.name, p.edm_type])) : null,
    version: serviceODataVersion(tab),
    result: null,
    show: 'all',
    note: null,
  };
  setStatus(`Querying ${params.entity_set} as ${a.label} and as ${b.label}...`);
  const answered = await readSides(run, ['a', 'b'], tabScope('query'));
  if (!answered) return;
  const ok = run.sides.a.rows || run.sides.b.rows;
  if (ok) addToHistory(tab, params, ok.length, Math.max(run.sides.a.elapsed, run.sides.b.elapsed));
}

// Send the query as the named sides and show the comparison with their
// answers. False when the user has moved on meanwhile.
async function readSides(run, names, scope) {
  const answers = await askAs(run, names, run.params);
  if (!scope.active()) return false;
  names.forEach((name, i) => { run.sides[name] = readAnswer(run, name, answers[i]); });

  const { a, b } = run.sides;
  run.note = null;
  run.result = a.rows && b.rows
    ? compareRows(a.rows, b.rows, run.keys, {
      a: answerIsComplete(a.data, run.params, a.rows.length),
      b: answerIsComplete(b.data, run.params, b.rows.length),
    })
    : null;

  const tab = getActiveTab();
  clearQueryResultCache(tab);
  closeNestedPanel();
  tab._comparison = run;
  renderComparison(tab);
  setStatus(comparisonSummary(run));
  askForPassword(run, run.sides, name => {
    setStatus(`Querying ${run.params.entity_set} as ${run.users[name].label}...`);
    return readSides(run, [name], tabScope('query'));
  });
  return true;
}

const askAs = (run, names, params) => invokePerUser('run_query', names.map(name => ({
  user: run.users[name].label,
  args: {
    profileName: state.currentProfile,
    servicePath: state.currentServicePath,
    params,
    runAs: run.users[name].user,
  },
})));

function readAnswer(run, name, { data, error, elapsed }) {
  if (error === undefined) {
    return { data, rows: extractRows(data) || [], total: extractTotalCount(data), elapsed };
  }
  const { user } = run.users[name];
  const problem = user ? parseRunAsError(error) : null;
  const text = problem ? problem.text
    : !user && isBrowserAuthProfile(state.currentProfile) ? browserAuthMessage(error) : error;
  return { error: text, problem, elapsed };
}

// Ask for the first missing or refused password among `sides`, then go on
// with `then(name)`: only that user is asked again, the answer of the other
// one is there already. A second missing password is asked for after that.
// If other users were chosen in the dialog, the whole query runs.
function askForPassword(run, sides, then) {
  const name = ['a', 'b'].find(n => sides[n].problem);
  if (!name) return;
  askRunAsPassword(
    run.users[name].user,
    refusedPasswordNote(sides[name].problem),
    () => (isStillCompared(run) ? then(name) : executeQuery(false)),
    name === 'b' ? 'compare' : 'main',
  );
}

function isStillCompared(run) {
  const tab = getActiveTab();
  if (tab._comparison !== run || !currentCompare(tab)) return false;
  const [a, b] = comparedUsers(tab);
  return sameLogon(a.user, run.users.a.user) && sameLogon(b.user, run.users.b.user);
}

// ── "Check by key" ──

// The rows the button would ask for: held by one page only, without a
// verdict, and not asked for before.
export const checkableRows = run => (run.result && run.typeByName && run.keys.length
  ? run.result.rows.filter(r => isOpen(r) && !r.asked)
  : []);

// Find out whether the rows that only one page holds are kept from the
// other user or merely on another page of theirs: ask both users for
// exactly these rows. See judgeByKey for why both.
export async function checkByKey() {
  const tab = getActiveTab();
  const run = tab?._comparison;
  if (!run || run.checking) return;
  const open = checkableRows(run);
  const batches = keyFilters(open, run.keys, run.typeByName, run.version);
  if (batches.length === 0) {
    open.forEach(r => { r.asked = true; });
    run.note = 'These rows cannot be asked for: the key is not among the columns read. Add it to $select, or leave $select empty.';
    renderComparison(tab);
    return;
  }

  const scope = tabScope('nav');
  const isCurrent = () => scope.active() && tab._comparison === run;
  let unknown = 0;
  run.checking = true;
  run.note = null;
  renderComparison(tab);
  for (const batch of batches.slice(0, MAX_CHECK_REQUESTS)) {
    setStatus(`Asking ${run.users.a.label} and ${run.users.b.label} for ${batch.rows.length} row(s) by key...`);
    const answers = await askAs(run, ['a', 'b'], keyFilterParams(run.params, batch.filter));
    if (!isCurrent()) break;
    const sides = { a: readAnswer(run, 'a', answers[0]), b: readAnswer(run, 'b', answers[1]) };
    const failed = ['a', 'b'].filter(n => sides[n].error);
    if (failed.length) {
      run.note = failed.map(n => `The check failed for ${run.users[n].label}: ${sides[n].error}`).join('\n');
      askForPassword(run, sides, () => checkByKey());
      break;
    }
    const hasMore = side => nextLinkPosition(side.data) !== null;
    batch.rows.forEach(r => { r.asked = true; });
    unknown += judgeByKey(
      batch.rows, run.keys, { a: sides.a.rows, b: sides.b.rows }, { a: hasMore(sides.a), b: hasMore(sides.b) },
    );
  }
  run.checking = false;
  if (unknown) {
    run.note = `${unknown} row(s) stay unknown: the service does not answer a filter on their key in a way that tells.`;
  }
  // Also after a Run that is still under way: "checking..." has to go.
  if (tab._comparison === run && getActiveTab() === tab) renderComparison(tab);
  if (isCurrent()) setStatus(run.note ? run.note.split('\n')[0] : comparisonSummary(run));
}

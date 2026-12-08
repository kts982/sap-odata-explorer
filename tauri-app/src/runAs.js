// ── "Run as": a tab's data requests as another user ──
//
// A developer's profile user usually has broad roles; the business users
// the service is built for do not. "Run as" sends one tab's data requests
// (Run, paging, row navigation, value-help rows) with another user's
// logon, on the same system and client, so the difference shows without a
// second profile per test user. Metadata and the service catalog keep the
// profile's logon: a business user often may not read the catalog at all.
//
// The tab only ever holds the user *name* (`tab.runAs`). The password goes
// to the backend once (`set_run_as_user`) and stays there, in memory for
// this session or, with "Remember password", in the OS keyring. Nothing in
// tab state, history, localStorage or a saved DOM snapshot can leak it.
//
// SAP locks a user after a few failed logons, so the backend discards a
// password SAP refused (HTTP 401) instead of sending it again; the next
// request then comes back here asking for it (`askRunAsPassword`).
//
// Sibling-circular with tabs.js / auth.js / executor.js, like the other
// modules: every cross-module call sits inside a function body.

import { invoke } from './vendor/tauri-core.js';
import { state } from './state.js';
import { safeHtml, raw } from './html.js';
import { setStatus } from './status.js';
import { getActiveTab, renderTabBar } from './tabs.js';
import { getProfileMeta, isOfflineProfile } from './auth.js';
import { parseRunAsError, sameSapUser } from './format.js';

// Users the open popover lists: [{ username, remembered }].
let _listedUsers = [];
// Re-runs the request that asked for a password, once it is given.
let _afterApply = null;

// The tab's "Run as" user, or null for the profile's own logon.
export function currentRunAs(tab = getActiveTab()) {
  return (tab && tab.runAs) || null;
}

// An error's text for display: a "Run as" error loses its marker.
export function runAsErrorText(error) {
  const problem = parseRunAsError(error);
  return problem ? problem.text : String(error);
}

function runAsAvailable(profileName = state.currentProfile) {
  return !!profileName && !!getProfileMeta(profileName) && !isOfflineProfile(profileName);
}

// What the button shows while no other user is set.
function ownUserLabel(profileName) {
  const meta = getProfileMeta(profileName);
  if (meta && meta.username) return meta.username;
  return meta && (meta.auth_mode === 'sso' || meta.auth_mode === 'browser') ? 'SSO user' : 'profile user';
}

// Button, band and tab mark for the active tab. Called on every tab
// restore and whenever the tab's profile or user changes.
export function updateRunAsUi() {
  const wrap = document.getElementById('runAsWrap');
  const band = document.getElementById('runAsBand');
  if (!wrap || !band) return;
  const profile = state.currentProfile;
  const available = runAsAvailable(profile);
  const runAs = available ? currentRunAs() : null;

  wrap.classList.toggle('hidden', !available);
  if (!available) closeRunAsPopover();
  document.getElementById('runAsLabel').textContent = runAs || ownUserLabel(profile);
  document.getElementById('btnRunAs').classList.toggle('run-as-active', !!runAs);

  if (runAs) {
    band.textContent = `Run as ${runAs} · this tab's data requests — service search and entity details stay with the profile's logon`;
    band.classList.remove('hidden');
  } else {
    band.classList.add('hidden');
  }
}

function setTabRunAs(username) {
  const tab = getActiveTab();
  if (!tab) return;
  tab.runAs = username || null;
  updateRunAsUi();
  renderTabBar();
}

function showNote(text, tone) {
  const note = document.getElementById('runAsNote');
  note.textContent = text || '';
  note.classList.remove('text-ox-red', 'text-ox-amber', 'text-ox-dim');
  note.classList.add(tone === 'error' ? 'text-ox-red' : tone === 'warn' ? 'text-ox-amber' : 'text-ox-dim');
  note.classList.toggle('hidden', !text);
}

// Below the button, or above it when the window has no room below: the
// query bar sits low while the entity details are expanded.
// The same sideways: the query bar wraps in a narrow window, and the
// button can end up at the left edge of its row, where a popover hanging
// from the button's right edge would run under the sidebar.
function placePopover() {
  const pop = document.getElementById('runAsPopover');
  const button = document.getElementById('btnRunAs').getBoundingClientRect();
  const row = document.getElementById('runAsWrap').parentElement.getBoundingClientRect();
  const height = pop.offsetHeight + 8;
  const above = button.bottom + height > window.innerHeight && button.top - height >= 0;
  pop.classList.toggle('top-full', !above);
  pop.classList.toggle('mt-1', !above);
  pop.classList.toggle('bottom-full', above);
  pop.classList.toggle('mb-1', above);
  const fromRightEdge = button.right - pop.offsetWidth >= row.left;
  pop.classList.toggle('right-0', fromRightEdge);
  pop.classList.toggle('left-0', !fromRightEdge);
}

function isPopoverOpen() {
  return !document.getElementById('runAsPopover').classList.contains('hidden');
}

export function closeRunAsPopover() {
  const pop = document.getElementById('runAsPopover');
  if (!pop) return;
  pop.classList.add('hidden');
  // Never leave a typed password sitting in a hidden field.
  document.getElementById('runAsPassword').value = '';
  _afterApply = null;
}

async function renderUserList() {
  const profile = state.currentProfile;
  const list = document.getElementById('runAsUserList');
  let users = [];
  try {
    users = await invoke('list_run_as_users', { profileName: profile });
  } catch (e) {
    showNote(String(e), 'error');
  }
  // The tab or its profile changed while the list was loading.
  if (profile !== state.currentProfile || !isPopoverOpen()) return;
  _listedUsers = Array.isArray(users) ? users : [];

  const active = currentRunAs();
  const row = (username, label, tag, isActive, forgettable) => safeHtml`
    <div class="flex items-center gap-2 px-3 py-1 cursor-pointer hover:bg-ox-hover ${isActive ? 'text-ox-amber' : 'text-ox-text'}"
      data-action="run-as-pick" data-user="${username}">
      <span class="w-3 shrink-0 text-center">${isActive ? '●' : ''}</span>
      <span class="font-mono flex-1 truncate">${label}</span>
      <span class="text-[10px] text-ox-dim shrink-0">${tag}</span>
      ${raw(forgettable
        ? safeHtml`<button type="button" class="text-ox-dim hover:text-ox-red px-1 shrink-0" data-action="run-as-forget" data-user="${username}" title="Forget ${username} and its password">&#215;</button>`
        : '<span class="px-1 shrink-0 invisible">&#215;</span>')}
    </div>`;
  const rows = [
    row('', ownUserLabel(profile), 'profile', !active, false),
    ..._listedUsers.map(u => row(
      u.username,
      u.username,
      u.remembered ? 'saved' : 'this session',
      sameSapUser(active, u.username),
      true,
    )),
  ];
  // A tab can name a user that is no longer listed (forgotten in another
  // tab, or its refused password was discarded). Show it, so the dot is
  // somewhere and the row can be clicked away.
  if (active && !_listedUsers.some(u => sameSapUser(u.username, active))) {
    rows.push(row(active, active, 'password needed', true, false));
  }
  list.innerHTML = rows.join('');
  placePopover();
}

// Open the popover. `opts.user` prefills the user (the password is then
// what is missing); `opts.note` says why it opened; `opts.onApplied` runs
// after a user was set with the Use button.
export async function openRunAsPopover(opts = {}) {
  if (!runAsAvailable()) return;
  const userInput = document.getElementById('runAsUser');
  const passwordInput = document.getElementById('runAsPassword');
  userInput.value = opts.user || '';
  passwordInput.value = '';
  document.getElementById('runAsRemember').checked = false;
  showNote(opts.note || '', 'warn');
  document.getElementById('runAsPopover').classList.remove('hidden');
  placePopover();
  _afterApply = typeof opts.onApplied === 'function' ? opts.onApplied : null;
  (opts.user ? passwordInput : userInput).focus();
  await renderUserList();
  syncRememberToUser();
}

export function toggleRunAsPopover() {
  if (isPopoverOpen()) closeRunAsPopover();
  else openRunAsPopover();
}

// A data request could not log on as the tab's user: ask for the password
// and repeat the request when it is given.
export function askRunAsPassword(user, note, onApplied) {
  openRunAsPopover({ user, note, onApplied });
}

// Typing the name of a remembered user ticks "Remember password": the
// checkbox states what will be true after Use, and unticking it for such a
// user deletes the saved password.
export function syncRememberToUser() {
  const typed = document.getElementById('runAsUser').value;
  const listed = _listedUsers.find(u => sameSapUser(u.username, typed));
  if (listed) document.getElementById('runAsRemember').checked = listed.remembered;
}

// A row of the list was clicked: '' is the profile's own user.
export function pickRunAsUser(username) {
  const after = _afterApply;
  setTabRunAs(username || null);
  closeRunAsPopover();
  setStatus(username
    ? `This tab's data requests now run as ${username}`
    : `This tab's data requests run as the profile's user again`);
  // Opened because a request needed a password, and the user chose
  // someone else instead: that request can go now.
  if (after) after();
}

export async function forgetRunAsUser(username) {
  const profile = state.currentProfile;
  if (!profile || !username) return;
  try {
    const msg = await invoke('forget_run_as_user', { profileName: profile, username });
    // Tabs of this profile that were running as that user fall back to
    // the profile's logon rather than asking for a password nobody wants.
    for (const tab of state.tabs) {
      if (tab.profile === profile && sameSapUser(tab.runAs, username)) tab.runAs = null;
    }
    updateRunAsUi();
    renderTabBar();
    setStatus(msg);
    showNote('', null);
  } catch (e) {
    showNote(String(e), 'error');
  }
  if (isPopoverOpen()) await renderUserList();
}

// The Use button (and Enter in either field).
export async function applyRunAsForm() {
  const profile = state.currentProfile;
  if (!runAsAvailable(profile)) return;
  const userInput = document.getElementById('runAsUser');
  const passwordInput = document.getElementById('runAsPassword');
  const username = userInput.value.trim();
  const password = passwordInput.value;
  const remember = document.getElementById('runAsRemember').checked;

  if (!username) {
    showNote('Enter a user name, or pick one from the list.', 'warn');
    userInput.focus();
    return;
  }
  // The profile's own user is no override.
  if (sameSapUser(username, getProfileMeta(profile)?.username)) {
    pickRunAsUser('');
    return;
  }
  if (!password) {
    // A listed user needs no password again: the backend has it.
    const listed = _listedUsers.find(u => sameSapUser(u.username, username));
    if (!listed) {
      showNote(`Enter the password for ${username.toUpperCase()}.`, 'warn');
      passwordInput.focus();
      return;
    }
    if (remember === listed.remembered) {
      pickRunAsUser(listed.username);
      return;
    }
    // Only "Remember password" changed: the backend saves, or deletes the
    // saved copy of, the password it already holds.
  }

  let outcome;
  try {
    outcome = await invoke('set_run_as_user', { profileName: profile, username, password, remember });
  } catch (e) {
    showNote(String(e), 'error');
    return;
  } finally {
    passwordInput.value = '';
  }
  // The tab or its profile changed while the keyring was written.
  if (profile !== state.currentProfile) return;

  const after = _afterApply;
  setTabRunAs(outcome.username);
  closeRunAsPopover();
  setStatus(outcome.warning
    || `This tab's data requests now run as ${outcome.username}`
      + (outcome.remembered ? ' (password saved in the OS keyring)' : ' (password kept for this session)'));
  if (after) after();
}

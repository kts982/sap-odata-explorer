// Loads the real desktop frontend (tauri-app/src/app.js and everything it
// imports) under plain Node, for the behaviour tests in
// scripts/test-app-state.mjs. No browser and no npm dependency.
//
// Two stand-ins:
//   - a small DOM. Every element with an id in index.html exists; asking
//     for an id that is not there returns null, as in a browser, so a
//     wiring line for a missing element throws here too. Markup assigned
//     through innerHTML is kept as text and NOT parsed: a click on
//     rendered markup is simulated with `clickAction`, which goes through
//     the same document-level click delegate in app.js.
//   - the backend. `invoke` records the call and asks `backend.on[cmd]`,
//     which may return a promise the test settles later. That is how the
//     "answer arrives after the user moved on" cases are written.
//
// Import this file before any module of the app: it installs the globals.

import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';

const HERE = dirname(fileURLToPath(import.meta.url));
const SRC = resolve(HERE, '..', '..', 'tauri-app', 'src');
export const srcUrl = name => `file://${resolve(SRC, name).replace(/\\/g, '/').replace(/^(?=[^/])/, '/')}`;

// ── DOM ──

const ENTITIES = { '&amp;': '&', '&lt;': '<', '&gt;': '>', '&quot;': '"', '&#39;': "'" };
const escapeText = s => String(s).replace(/[&<>]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' })[c]);
const textOf = html => html.replace(/<[^>]*>/g, ' ').replace(/&(?:amp|lt|gt|quot|#39);/g, m => ENTITIES[m]).replace(/\s+/g, ' ').trim();
const camel = s => s.replace(/-([a-z])/g, (_, c) => c.toUpperCase());

class ClassList {
  constructor(names = '') { this.set = new Set(names.split(/\s+/).filter(Boolean)); }
  add(...names) { names.forEach(n => this.set.add(n)); }
  remove(...names) { names.forEach(n => this.set.delete(n)); }
  contains(name) { return this.set.has(name); }
  toggle(name, force) {
    const on = force === undefined ? !this.set.has(name) : !!force;
    if (on) this.set.add(name); else this.set.delete(name);
    return on;
  }
  toString() { return [...this.set].join(' '); }
}

// One compound selector: tag, #id, .class, [attr], [attr="value"].
// Combinators are not supported and throw, so that a selector this DOM
// cannot answer fails the test instead of silently matching nothing.
function matchesCompound(el, selector) {
  let rest = selector.trim();
  const tag = /^[a-zA-Z][\w-]*/.exec(rest);
  if (tag) {
    if (el.tagName !== tag[0].toUpperCase()) return false;
    rest = rest.slice(tag[0].length);
  }
  while (rest) {
    const m = /^(?:#([\w-]+)|\.([\w-]+)|\[([\w-]+)(?:="([^"]*)")?\])/.exec(rest);
    if (!m) throw new Error(`app-harness: unsupported selector '${selector}'`);
    if (m[1] && el.id !== m[1]) return false;
    if (m[2] && !el.classList.contains(m[2])) return false;
    if (m[3]) {
      const actual = el.getAttribute(m[3]);
      if (actual === null || (m[4] !== undefined && actual !== m[4])) return false;
    }
    rest = rest.slice(m[0].length);
  }
  return true;
}

class FakeElement {
  constructor(tag) {
    this.tagName = tag.toUpperCase();
    this.classList = new ClassList();
    this.dataset = {};
    this.style = {};
    this.attributes = {};
    this.children = [];
    this.parentNode = null;
    this.container = null;
    this.listeners = {};
    this.id = '';
    this.text = '';
    this.checked = false;
    this.html = '';
  }
  // As in a browser, a field holds text whatever is assigned to it.
  get value() { return this.text; }
  set value(v) { this.text = String(v ?? ''); }
  get className() { return this.classList.toString(); }
  set className(v) { this.classList = new ClassList(v); }
  get innerHTML() { return this.html + this.children.map(c => c.outerHTML).join(''); }
  set innerHTML(v) { this.children = []; this.html = String(v); }
  get outerHTML() {
    const tag = this.tagName.toLowerCase();
    return `<${tag} class="${this.className}">${this.innerHTML}</${tag}>`;
  }
  get textContent() { return textOf(this.innerHTML); }
  set textContent(v) { this.children = []; this.html = escapeText(v ?? ''); }
  getAttribute(name) {
    if (name.startsWith('data-')) return this.dataset[camel(name.slice(5))] ?? null;
    if (name === 'id') return this.id || null;
    return this.attributes[name] ?? null;
  }
  setAttribute(name, value) {
    if (name.startsWith('data-')) this.dataset[camel(name.slice(5))] = String(value);
    else if (name === 'id') this.id = String(value);
    else if (name === 'class') this.className = String(value);
    else this.attributes[name] = String(value);
  }
  removeAttribute(name) { delete this.attributes[name]; }
  // For an element of index.html, the closest element around it that has an
  // id (`container`): only those exist here.
  get parentElement() { return this.parentNode || this.container || (this === document.body ? null : document.body); }
  appendChild(child) { child.remove(); child.parentNode = this; this.children.push(child); return child; }
  insertBefore(child, before) {
    child.remove();
    const at = this.children.indexOf(before);
    child.parentNode = this;
    this.children.splice(at < 0 ? this.children.length : at, 0, child);
    return child;
  }
  remove() {
    if (!this.parentNode) return;
    this.parentNode.children = this.parentNode.children.filter(c => c !== this);
    this.parentNode = null;
  }
  matches(selector) { return selector.split(',').some(s => matchesCompound(this, s)); }
  closest(selector) {
    for (let el = this; el; el = el.parentNode) if (el.matches(selector)) return el;
    return null;
  }
  querySelectorAll(selector) {
    return this.children.flatMap(c => [...(c.matches(selector) ? [c] : []), ...c.querySelectorAll(selector)]);
  }
  querySelector(selector) { return this.querySelectorAll(selector)[0] || null; }
  addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); }
  dispatch(type, init = {}) {
    const path = [];
    for (let el = this; el; el = el.parentNode || el.container) path.push(el);
    let stopped = false;
    const event = {
      type,
      target: this,
      preventDefault() {},
      stopPropagation() { stopped = true; },
      composedPath: () => [...path, document],
      ...init,
    };
    for (const el of [...path, document]) {
      for (const fn of el.listeners[type] || []) fn(event);
      if (stopped) break;
    }
  }
  dispatchEvent(event) { this.dispatch(event.type); }
  click() { this.dispatch('click'); }
  focus() { document.activeElement = this; }
  blur() {}
  select() {}
  setSelectionRange() {}
  scrollIntoView() {}
  getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 }; }
}

const VOID_TAGS = new Set(['input', 'br', 'hr', 'img', 'link', 'meta', 'path', 'circle', 'line', 'rect', 'polyline']);

function elementsOf(html) {
  const byId = new Map();
  const open = [];
  const tagRe = /<(\/?[a-zA-Z][\w-]*)((?:\s+[\w:-]+(?:\s*=\s*(?:"[^"]*"|'[^']*'))?)*)\s*\/?>/g;
  const attrRe = /([\w:-]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'))?/g;
  for (const [, tag, attrs] of html.replace(/<!--[\s\S]*?-->/g, '').matchAll(tagRe)) {
    if (tag.startsWith('/')) {
      const at = open.map(o => o.tag).lastIndexOf(tag.slice(1).toLowerCase());
      if (at >= 0) open.length = at;
      continue;
    }
    const el = new FakeElement(tag);
    for (const [, name, dq, sq] of attrs.matchAll(attrRe)) {
      const value = dq ?? sq ?? '';
      el.setAttribute(name, value);
      if (name === 'value') el.value = value;
      if (name === 'checked') el.checked = true;
    }
    if (el.id) {
      byId.set(el.id, el);
      el.container = open.findLast(o => o.el.id)?.el || null;
    }
    if (!VOID_TAGS.has(tag.toLowerCase())) open.push({ tag: tag.toLowerCase(), el });
  }
  return byId;
}

const byId = elementsOf(readFileSync(resolve(SRC, 'index.html'), 'utf8'));
const body = new FakeElement('body');

const document = {
  body,
  activeElement: body,
  listeners: {},
  getElementById: id => byId.get(id) || body.querySelector(`#${id}`),
  createElement: tag => new FakeElement(tag),
  querySelectorAll: s => [...byId.values(), body].flatMap(el => [...(el.matches(s) ? [el] : []), ...el.querySelectorAll(s)]),
  querySelector: s => document.querySelectorAll(s)[0] || null,
  addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); },
};

const storage = new Map();
const localStorage = {
  getItem: k => storage.get(k) ?? null,
  setItem: (k, v) => storage.set(k, String(v)),
  removeItem: k => storage.delete(k),
  clear: () => storage.clear(),
};

export const clipboard = { text: null };

// ── Backend ──

export const backend = {
  calls: [],
  on: {},
  // Arguments of every recorded call of one command.
  argsOf(cmd) { return this.calls.filter(c => c.cmd === cmd).map(c => c.args); },
};

const define = (name, value) => Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
define('document', document);
define('localStorage', localStorage);
define('navigator', { clipboard: { writeText: async t => { clipboard.text = t; } } });
define('window', globalThis);
define('innerHeight', 900);
define('confirm', () => true);
define('__TAURI_INTERNALS__', {
  transformCallback: () => 0,
  invoke(cmd, args) {
    backend.calls.push({ cmd, args });
    const handler = backend.on[cmd];
    if (!handler) return Promise.reject(`app-harness: no answer defined for '${cmd}'`);
    return Promise.resolve().then(() => handler(args));
  },
});

// ── Driving the app ──

export const el = id => {
  const found = document.getElementById(id);
  if (!found) throw new Error(`no element #${id}`);
  return found;
};
// Text of the floating row / related-rows panel, null while it is closed.
export const nestedPanel = () => document.getElementById('nestedPanel')?.textContent ?? null;
export const closeNested = () => document.getElementById('nestedPanel')?.remove();
export const isHidden = id => el(id).classList.contains('hidden');

// Let pending promise chains run to their end.
export async function settle() {
  for (let i = 0; i < 5; i++) await new Promise(r => setImmediate(r));
}

export function deferred() {
  let resolvePromise, rejectPromise;
  const promise = new Promise((res, rej) => { resolvePromise = res; rejectPromise = rej; });
  return { promise, resolve: resolvePromise, reject: rejectPromise };
}

export async function click(id) {
  el(id).click();
  await settle();
}

// A click on rendered markup carrying `data-action` (and more data-*).
// `within` = the id of the element that holds the markup, where it matters
// that the click is inside it.
export async function clickAction(action, data = {}, within = null) {
  const target = new FakeElement('button');
  target.container = within && document.getElementById(within);
  target.dataset = { action, ...Object.fromEntries(Object.entries(data).map(([k, v]) => [k, String(v)])) };
  target.click();
  await settle();
}

export async function startApp() {
  await import(srcUrl('app.js'));
  for (const fn of document.listeners.DOMContentLoaded || []) fn({ type: 'DOMContentLoaded' });
  await settle();
}

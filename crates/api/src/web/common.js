// oxrtc's web interface: what every page shares. Plain script, no module
// loader, no framework; every page's own script runs after this one (defer).
'use strict';

(function () {
  const OX = {};

  /** The page's query. */
  OX.params = new URLSearchParams(location.search);
  // A page served under `/<name>/` (MediaMTX's layout) names its stream in a
  // meta element, which a query of the address overrides.
  const seed = document.querySelector('meta[name="oxrtc-query"]');
  if (seed) {
    for (const [key, value] of new URLSearchParams(seed.content)) {
      if (!OX.params.has(key)) OX.params.set(key, value);
    }
  }

  /** The first element `selector` finds under `root`. */
  OX.$ = (selector, root) => (root || document).querySelector(selector);

  /**
   * Builds an element. `attrs`: `class`, `text`, `on<event>` handlers,
   * `data` (dataset), the properties `checked`, `value`, `disabled`,
   * `hidden`, `open`, `selected`, anything else an attribute (null or false
   * left out). Children are nodes or strings (text, never HTML).
   */
  OX.el = function (tag, attrs, ...children) {
    const node = tag.startsWith('svg:')
      ? document.createElementNS('http://www.w3.org/2000/svg', tag.slice(4))
      : document.createElement(tag);
    for (const [key, value] of Object.entries(attrs || {})) {
      if (value === null || value === undefined || value === false) continue;
      if (key === 'class') node.setAttribute('class', value);
      else if (key === 'text') node.textContent = value;
      else if (key === 'data') Object.assign(node.dataset, value);
      else if (key.startsWith('on') && typeof value === 'function') node.addEventListener(key.slice(2), value);
      else if (['checked', 'value', 'disabled', 'hidden', 'open', 'selected', 'readOnly'].includes(key)) node[key] = value;
      else node.setAttribute(key, value === true ? '' : String(value));
    }
    OX.append(node, children);
    return node;
  };

  /** Appends nodes and strings (as text). */
  OX.append = function (node, children) {
    for (const child of children.flat(Infinity)) {
      if (child === null || child === undefined || child === false) continue;
      node.append(child instanceof Node ? child : document.createTextNode(String(child)));
    }
    return node;
  };

  /** Replaces what `node` holds. */
  OX.fill = function (node, ...children) {
    node.replaceChildren();
    return OX.append(node, children);
  };

  /** An error the server answered, its own words kept. */
  class ApiError extends Error {
    constructor(status, message) {
      super(message || 'HTTP ' + status);
      this.status = status;
    }
  }
  OX.ApiError = ApiError;

  /** A request to this server; throws `ApiError` on an answer that is not 2xx. */
  OX.api = async function (path, options) {
    const response = await fetch(path, Object.assign({ cache: 'no-store', credentials: 'same-origin' }, options || {}));
    if (response.status === 401) OX.toLogin();
    if (!response.ok) {
      let text = '';
      try { text = (await response.text()).trim(); } catch (_) { /* no body */ }
      throw new ApiError(response.status, text || response.status + ' ' + response.statusText);
    }
    return response;
  };

  /** The login page, back here once logged in (D58): the session ended. */
  OX.toLogin = function () {
    // Relative to the page's base: `cam/publish` for `/cam/publish`, the file's
    // name for a page of the root.
    const root = new URL('.', document.baseURI).pathname;
    const here = location.pathname.startsWith(root) ? location.pathname.slice(root.length) : location.pathname.split('/').pop();
    const page = (here || 'index.html') + location.search;
    location.assign(new URL('login.html?next=' + encodeURIComponent(page), document.baseURI).href);
  };

  /** Whether a source in `state` delivers media: dialled, or published into. */
  OX.live = state => state === 'running' || state === 'publishing';

  /** Ends the login session and goes to the login page. */
  OX.logout = async function () {
    try {
      await fetch('api/logout', { method: 'POST', credentials: 'same-origin', cache: 'no-store' });
    } catch (_) { /* the login page says whether it ended */ }
    location.assign('login.html');
  };

  /** A request answered with JSON. */
  OX.json = async (path, options) => (await OX.api(path, options)).json();

  /** A path of this server as a WebSocket URL. */
  OX.wsUrl = function (path) {
    const url = new URL(path, document.baseURI);
    url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
    return url.href;
  };

  /** A stream name or source as a query value. */
  OX.q = encodeURIComponent;

  /** Bytes, read by a person. */
  OX.bytes = function (n) {
    if (typeof n !== 'number' || !isFinite(n)) return '-';
    const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
    let i = 0;
    while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
    return (i === 0 ? n : n.toFixed(n < 10 ? 1 : 0)) + ' ' + units[i];
  };

  /** A count of seconds, read by a person. */
  OX.duration = function (seconds) {
    seconds = Math.max(0, Math.floor(seconds));
    const d = Math.floor(seconds / 86400);
    const h = Math.floor((seconds % 86400) / 3600);
    const m = Math.floor((seconds % 3600) / 60);
    const s = seconds % 60;
    if (d) return d + ' d ' + h + ' h';
    if (h) return h + ' h ' + m + ' min';
    if (m) return m + ' min ' + s + ' s';
    return s + ' s';
  };

  /** A short message in the corner, read out by screen readers. */
  OX.say = function (message, kind) {
    let box = document.getElementById('toasts');
    if (!box) {
      box = OX.el('div', { id: 'toasts', role: 'status', 'aria-live': 'polite' });
      document.body.append(box);
    }
    const toast = OX.el('div', { class: 'toast ' + (kind || '') }, message);
    box.append(toast);
    setTimeout(() => toast.remove(), kind === 'bad' ? 9000 : 4000);
  };

  /** Copies `text`; the clipboard API needs a secure page, the fallback does not. */
  OX.copy = async function (text) {
    if (navigator.clipboard && window.isSecureContext) {
      try {
        await navigator.clipboard.writeText(text);
        return true;
      } catch (_) { /* fall back */ }
    }
    const area = OX.el('textarea', { class: 'sr-only', 'aria-hidden': 'true', readonly: true });
    area.value = text;
    document.body.append(area);
    area.select();
    let done = false;
    try { done = document.execCommand('copy'); } catch (_) { done = false; }
    area.remove();
    return done;
  };

  /** A copy button for `text()`, which says what it did. */
  OX.copyButton = function (text, label) {
    const button = OX.el('button', { type: 'button', class: 'small', 'aria-label': label || 'Copy' }, 'Copy');
    button.addEventListener('click', async () => {
      const done = await OX.copy(typeof text === 'function' ? text() : text);
      button.textContent = done ? 'Copied' : 'Copy failed';
      OX.say(done ? 'Copied to the clipboard' : 'The browser refused to copy: select the text and copy it', done ? 'ok' : 'bad');
      setTimeout(() => { button.textContent = 'Copy'; }, 1500);
    });
    return button;
  };

  /**
   * Runs `task` now and every `ms` while the page is visible (one at a
   * time). Returns { stop, now, paused }.
   */
  OX.every = function (ms, task) {
    let timer = null;
    let stopped = false;
    let running = false;
    const control = { paused: false };
    async function tick() {
      timer = null;
      if (stopped || running) return;
      if (!control.paused && document.visibilityState === 'visible') {
        running = true;
        try { await task(); } catch (error) { console.warn(error); }
        running = false;
      }
      if (!stopped) timer = setTimeout(tick, ms);
    }
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'visible' && !timer && !running && !stopped) tick();
    });
    control.stop = () => { stopped = true; if (timer) clearTimeout(timer); };
    control.now = () => { if (timer) clearTimeout(timer); tick(); };
    tick();
    return control;
  };

  /** A modal question; resolves true when the operator confirms. */
  OX.confirm = function (title, text, action, danger) {
    return new Promise(resolve => {
      const ok = OX.el('button', { type: 'button', class: 'primary' + (danger ? ' danger' : '') }, action || 'OK');
      const cancel = OX.el('button', { type: 'button' }, 'Cancel');
      const heading = OX.el('h2', { id: 'dialog-title', text: title });
      const dialog = OX.el('dialog', { 'aria-labelledby': 'dialog-title', 'aria-describedby': 'dialog-text' },
        heading, OX.el('p', { id: 'dialog-text', text: text }), OX.el('div', { class: 'row' }, cancel, ok));
      let answer = false;
      ok.addEventListener('click', () => { answer = true; dialog.close(); });
      cancel.addEventListener('click', () => dialog.close());
      dialog.addEventListener('close', () => { dialog.remove(); resolve(answer); });
      document.body.append(dialog);
      dialog.showModal();
      cancel.focus();
    });
  };

  /** What `GET /api` says, refreshed by `OX.server.refresh()`. */
  let facts = null;
  OX.server = {
    get: () => facts || OX.server.refresh(),
    refresh: () => (facts = OX.json('api').catch(error => { facts = null; throw error; })),
  };

  /** Whether the API lets this client do `what` (`GET /api`'s `allow`). */
  OX.allows = async function (what) {
    const info = await OX.server.get();
    return !!(info.allow && info.allow[what]);
  };

  function markCurrentPage() {
    // Relative to the page's base, so that `/cam/` (MediaMTX's layout) is no page of the nav.
    const root = new URL('.', document.baseURI).pathname;
    const page = location.pathname.slice(root.length) || 'index.html';
    for (const link of document.querySelectorAll('header.top nav a')) {
      if (link.getAttribute('href') === page) link.setAttribute('aria-current', 'page');
    }
  }

  /** Elements that need a permission (`data-needs`): shown when allowed, removed otherwise. */
  function applyPermissions(info) {
    for (const node of document.querySelectorAll('[data-needs]')) {
      const allowed = info.allow && info.allow[node.dataset.needs];
      if (allowed) node.hidden = false;
      else node.remove();
    }
  }

  /** *Log out* in the header when the page reads the API by a login session. */
  function logoutButton(info) {
    const header = OX.$('header.top');
    if (!info.session || !header || OX.$('.logout', header)) return;
    header.append(OX.el('button', { type: 'button', class: 'small logout', onclick: OX.logout }, 'Log out'));
  }

  function footer(info) {
    const box = document.getElementById('server');
    if (!box) return;
    const parts = [OX.el('span', {}, 'oxrtc ', OX.el('strong', { text: info.oxrtc_version || info.version }),
      info.oxrtc_version ? ' (go2rtc API ' + String(info.version).split('+')[0] + ')' : '')];
    if (typeof info.uptime_seconds === 'number') parts.push(OX.el('span', {}, 'up ' + OX.duration(info.uptime_seconds)));
    const memory = info.output_memory;
    if (memory && typeof memory.budget === 'number') {
      parts.push(OX.el('span', { title: 'The memory budget of every reader that writes over HTTP or a WebSocket' },
        'output memory ' + OX.bytes(memory.held) + ' of ' + OX.bytes(memory.budget) + ', ' + memory.readers + ' reader' + (memory.readers === 1 ? '' : 's') +
        (memory.skips ? ', ' + memory.skips + ' skipped' : '')));
    }
    if (info.config_path) parts.push(OX.el('span', {}, 'config ', OX.el('code', { text: info.config_path })));
    OX.fill(box, parts);
  }

  OX.ready = new Promise(resolve => {
    document.addEventListener('DOMContentLoaded', () => {
      markCurrentPage();
      OX.server.get().then(info => {
        applyPermissions(info);
        logoutButton(info);
        footer(info);
        resolve(info);
        setInterval(() => { if (document.visibilityState === 'visible') OX.server.refresh().then(footer, () => {}); }, 15000);
      }, error => {
        OX.say('The server did not answer: ' + error.message, 'bad');
        resolve({ allow: {} });
      });
    });
  });

  window.OX = OX;
})();

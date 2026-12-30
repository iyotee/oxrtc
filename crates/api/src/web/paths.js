// The paths page (N-PATHS-REGEX PA3): the table of the file's `paths:` in the
// order a lookup tries it (GET /api/paths/table), the live streams placed in
// it, a box that asks the dry run (GET /api/paths/resolve) why a name is or is
// not served, and add, edit and delete of an entry through /api/paths/config
// when the API lets this client change paths. Text goes in by textContent
// only (OX.el), never as markup.
'use strict';

(function () {
  const { el, fill, q } = OX;
  const box = document.getElementById('paths-box');
  const SECRET = '<redacted>';
  const JSON_TYPE = { 'Content-Type': 'application/json' };
  const ui = { table: null, seen: '', canChange: false, editing: null };
  const parts = {};

  const count = n => (typeof n === 'number' ? n.toLocaleString() : '0');

  function kindBadge(kind) {
    const label = { plain: 'name', pattern: 'pattern', all_others: 'all others', none: 'no entry', stream: 'stream' }[kind] || kind;
    return el('span', { class: 'badge ' + (kind === 'none' ? 'state-failed' : 'state-idle'), text: label });
  }

  function sourceCell(row) {
    if (row.source === 'publisher') return el('span', { class: 'muted', text: 'waits for a publisher' });
    return el('div', {}, row.source === 'redirect' ? el('span', { class: 'muted', text: 'redirects to ' }) : null,
      row.templates.map(t => el('div', {}, el('code', { text: t }))));
  }

  function settingsText(s) {
    const out = [];
    if (s.on_demand === true) out.push('on demand');
    if (s.max_readers) out.push('at most ' + s.max_readers + ' readers');
    if (!s.override_publisher) out.push('keeps its publisher');
    if (s.max_dynamic) out.push('at most ' + s.max_dynamic + ' dynamic');
    return out.join(', ') || 'defaults';
  }

  // ---- The table ---------------------------------------------------------

  function entryRow(row) {
    const actions = ui.canChange
      ? el('td', { class: 'actions', 'data-label': 'Actions' },
        el('button', { type: 'button', class: 'small', onclick: () => edit(row.conf_name), 'aria-label': 'Edit ' + row.conf_name }, 'Edit'),
        el('button', { type: 'button', class: 'small danger', onclick: () => remove(row.conf_name), 'aria-label': 'Delete ' + row.conf_name }, 'Delete'))
      : null;
    return el('tr', {},
      el('td', { 'data-label': '#', class: 'num', text: row.position }),
      el('td', { 'data-label': 'Entry' }, el('code', { text: row.conf_name })),
      el('td', { 'data-label': 'Kind' }, kindBadge(row.kind)),
      el('td', { 'data-label': 'Source' }, sourceCell(row)),
      el('td', { 'data-label': 'Settings', text: settingsText(row.settings) }),
      el('td', { 'data-label': 'Set, not applied yet' }, row.families.length
        ? el('ul', { class: 'tally' }, row.families.map(f => el('li', {}, el('span', { class: 'word', text: f }))))
        : el('span', { class: 'muted', text: 'none' })),
      actions);
  }

  function renderTable() {
    const table = ui.table;
    if (!table) return;
    const head = ['#', 'Entry', 'Kind', 'Source', 'Settings', 'Set, not applied yet'].concat(ui.canChange ? ['Actions'] : []);
    fill(parts.entries,
      el('h2', { text: 'Entries, in the order a name is looked up' }),
      el('p', { class: 'muted' }, 'A name is looked up as an exact entry first, then by each pattern in this order (the first that matches wins), then by ',
        el('code', { text: 'all_others' }), '. A key listed under "set, not applied yet" is read and checked, and this build does not apply it to a stream.'),
      table.entries.length
        ? el('table', { class: 'cards' },
          el('caption', { class: 'sr-only' }, 'The paths: entries in lookup order'),
          el('thead', {}, el('tr', {}, head.map(h => el('th', { scope: 'col', text: h })))),
          el('tbody', {}, table.entries.map(entryRow)))
        : el('p', { class: 'notice' }, 'The file has no ', el('code', { text: 'paths:' }), ' entry.'));
    const rows = table.live.map(item => el('tr', {},
      el('td', { 'data-label': 'Stream' }, el('a', { href: 'stream.html?src=' + q(item.name), text: item.name })),
      el('td', { 'data-label': 'Entry' }, item.conf_name === null
        ? el('span', { class: 'muted', text: 'none: a stream of the file or the API' }) : el('code', { text: item.conf_name })),
      el('td', { 'data-label': 'Kind' }, kindBadge(item.kind)),
      el('td', { 'data-label': 'Captures' }, item.captures.length ? item.captures.map((c, i) => el('div', {}, el('code', { text: '$G' + (i + 1) }), ' = ', c)) : el('span', { class: 'muted', text: 'none' })),
      el('td', { 'data-label': 'Links' }, el('a', { href: 'links.html?src=' + q(item.name), text: 'links' }))));
    fill(parts.live,
      el('h2', { text: 'Live streams and their entry' }),
      table.live.length
        ? el('table', { class: 'cards' },
          el('caption', { class: 'sr-only' }, 'The streams the server holds'),
          el('thead', {}, el('tr', {}, ['Stream', 'Entry', 'Kind', 'Captures', 'Links'].map(h => el('th', { scope: 'col', text: h })))),
          el('tbody', {}, rows))
        : el('p', { class: 'muted', text: 'No stream is running.' }),
      table.live_count > table.live.length
        ? el('p', { class: 'muted', text: 'The first ' + count(table.live.length) + ' of ' + count(table.live_count) + ' streams.' }) : null);
  }

  async function load() {
    try {
      const next = await OX.json('api/paths/table');
      // Drawn again only when something changed: a keyboard user keeps the focus.
      const seen = JSON.stringify(next);
      if (seen === ui.seen) return;
      ui.seen = seen;
      ui.table = next;
      renderTable();
    } catch (error) {
      const refused = error.status === 422 || error.status === 501;
      fill(parts.entries, el('p', { class: 'notice ' + (refused ? 'warn' : 'bad'), role: 'alert' },
        refused ? 'The table is not available: ' + error.message : 'The table did not load: ' + error.message));
      fill(parts.live);
    }
  }

  // ---- The dry run -------------------------------------------------------

  function answer(r) {
    const lines = [];
    lines.push(el('p', { role: 'status' },
      el('code', { class: 'asked', text: r.name }), ' ',
      el('span', { class: 'badge ' + (r.accepted ? 'state-running' : 'state-failed'), text: r.accepted ? 'would be served' : 'would be refused' }),
      ' ', kindBadge(r.kind), r.conf_name ? [' entry ', el('code', { class: 'entry', text: r.conf_name })] : null,
      r.live ? ' · a stream of this name exists now' : null));
    if (r.reason) lines.push(el('p', { class: 'notice bad' }, el('strong', { text: r.reason.code }), ': ', r.reason.message));
    if (r.captures.length) lines.push(el('p', {}, 'Captures: ', r.captures.map((c, i) => el('span', {}, el('code', { text: '$G' + (i + 1) }), ' = ', el('code', { text: c }), ' '))));
    if (r.sources.length) lines.push(el('div', {}, el('p', { text: 'Sources, as they would be built for this name' }), el('ol', { class: 'sources' }, r.sources.map(s => el('li', {}, el('code', { text: s }))))));
    if (r.redirect) lines.push(el('p', {}, 'Redirects to ', el('code', { text: r.redirect })));
    if (r.settings) lines.push(el('p', { class: 'muted', text: 'Settings in force: ' + settingsText(r.settings) }));
    if (r.unserved.length) lines.push(el('p', {}, 'Set on the entry and not applied yet: ', r.unserved.map(u => el('code', { text: u.key + ' (' + u.family + ') ' }))));
    for (const note of r.notes) lines.push(el('p', { class: 'muted', text: note }));
    return lines;
  }

  async function ask(event) {
    event.preventDefault();
    const name = parts.name.value.trim();
    if (!name) { fill(parts.result, el('p', { class: 'notice warn', text: 'Type a name first.' })); parts.name.focus(); return; }
    try {
      const r = await OX.json('api/paths/resolve?name=' + q(name) + '&query=' + q(parts.query.value));
      fill(parts.result, answer(r));
    } catch (error) {
      fill(parts.result, el('p', { class: 'notice bad', role: 'alert' }, error.status === 429 ? 'Too many questions: wait a minute.' : 'No answer: ' + error.message));
    }
  }

  function testBox() {
    parts.name = el('input', { id: 'test-name', type: 'text', autocomplete: 'off', spellcheck: 'false', placeholder: 'live/cam7', maxlength: '1024' });
    parts.query = el('input', { id: 'test-query', type: 'text', autocomplete: 'off', spellcheck: 'false', placeholder: 'a=b (optional)', maxlength: '1024' });
    parts.result = el('div', { 'aria-live': 'polite' });
    return el('section', { 'aria-labelledby': 'test-title' },
      el('h2', { id: 'test-title', text: 'Test a name' }),
      el('p', { class: 'muted', text: 'Asks what the table would do with a name, without creating a stream or connecting anywhere.' }),
      el('form', { class: 'toolbar', onsubmit: ask },
        el('label', { for: 'test-name', text: 'Name' }), parts.name,
        el('label', { for: 'test-query', text: 'Query' }), parts.query,
        el('button', { type: 'submit', class: 'primary' }, 'Test')),
      parts.result);
  }

  // ---- Add, edit, delete -------------------------------------------------

  function editorBox() {
    parts.form = el('form', { class: 'stack', hidden: true, onsubmit: save, 'aria-labelledby': 'edit-title' });
    return parts.form;
  }

  function fieldRow(id, label, control, hint) {
    return el('div', { class: 'field' }, el('label', { for: id, text: label }), control, hint ? el('span', { class: 'hint', text: hint }) : null);
  }

  function openForm(name, conf) {
    ui.editing = name;
    ui.before = conf;
    const adding = name === null;
    const get = key => (conf && conf[key] !== undefined ? conf[key] : '');
    const key = el('input', { id: 'edit-key', type: 'text', value: adding ? '' : name, readOnly: !adding, autocomplete: 'off', spellcheck: 'false', required: true });
    const source = el('input', { id: 'edit-source', type: 'text', value: get('source') === 'publisher' ? '' : get('source'), autocomplete: 'off', spellcheck: 'false' });
    const sources = el('textarea', { id: 'edit-sources', rows: '3', spellcheck: 'false' });
    sources.value = (get('sources') || []).join('\n');
    const demand = el('input', { id: 'edit-demand', type: 'checkbox', checked: get('sourceOnDemand') === true });
    const readers = el('input', { id: 'edit-readers', type: 'number', min: '0', value: String(get('maxReaders') || 0) });
    const extra = el('textarea', { id: 'edit-extra', rows: '3', spellcheck: 'false', placeholder: '{"sourceOnDemandCloseAfter": "30s"}' });
    parts.fields = { key, source, sources, demand, readers, extra };
    parts.formStatus = el('p', { role: 'status', 'aria-live': 'polite' });
    fill(parts.form,
      el('h2', { id: 'edit-title', text: adding ? 'Add an entry' : 'Edit ' + name }),
      el('p', { class: 'muted' }, 'A change is applied to the server at once: a new name or pattern plays, a deleted one stops. It is not written to the file. A source shown as ',
        el('code', { text: SECRET }), ' keeps its secret when you leave it as it is.'),
      fieldRow('edit-key', 'Name or pattern', key, 'cam1, or a regular expression starting with ~ such as ~^cam(\\d+)$'),
      fieldRow('edit-source', 'Source', source, 'a URL; $G1 is the first capture of a pattern, $MTX_PATH the name asked'),
      fieldRow('edit-sources', 'Sources, one per line (instead of Source)', sources),
      fieldRow('edit-demand', 'Pull only while someone reads (sourceOnDemand)', demand),
      fieldRow('edit-readers', 'At most this many readers (0 is no limit)', readers),
      fieldRow('edit-extra', 'Other keys, as JSON (optional)', extra),
      el('div', { class: 'row' }, el('button', { type: 'submit', class: 'primary' }, adding ? 'Add' : 'Save'), el('button', { type: 'button', onclick: closeForm }, 'Cancel')),
      parts.formStatus);
    parts.form.hidden = false;
    key.focus();
  }

  function closeForm() {
    parts.form.hidden = true;
    ui.editing = null;
    fill(parts.form);
    parts.add.focus();
  }

  function bodyOf() {
    const f = parts.fields;
    const body = {};
    const extra = f.extra.value.trim();
    if (extra) {
      let parsed;
      try { parsed = JSON.parse(extra); } catch (error) { throw new Error('The other keys are not JSON: ' + error.message); }
      if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error('The other keys are a JSON object.');
      Object.assign(body, parsed);
    }
    const lines = f.sources.value.split('\n').map(s => s.trim()).filter(Boolean);
    if (lines.length) {
      body.sources = lines;
    } else {
      // A patch keeps what it does not name: a field the operator emptied is said.
      const source = f.source.value.trim();
      const had = ui.before || {};
      if (source) body.source = source;
      else if (had.source && had.source !== 'publisher') body.source = 'publisher';
      if (had.sources && had.sources.length) body.sources = [];
    }
    body.sourceOnDemand = f.demand.checked;
    body.maxReaders = parseInt(f.readers.value || '0', 10) || 0;
    return body;
  }

  async function save(event) {
    event.preventDefault();
    const adding = ui.editing === null;
    const name = parts.fields.key.value.trim();
    let body;
    try { body = bodyOf(); } catch (error) { fill(parts.formStatus, el('span', { class: 'error-text', text: error.message })); return; }
    let method = adding ? 'POST' : 'PATCH';
    if (!adding && body.sources && body.sources.length && !(ui.before.sources || []).length) {
      // The entry writes `source`, which a patch cannot take away, and the two
      // cannot stand together: the entry is replaced by itself without it.
      method = 'PUT';
      body = Object.assign({}, ui.before, body);
      delete body.source;
    }
    try {
      await OX.api('api/paths/config?name=' + q(name), { method, headers: JSON_TYPE, body: JSON.stringify(body) });
      OX.say((adding ? 'Added ' : 'Saved ') + name, 'ok');
      closeForm();
      await load();
    } catch (error) {
      fill(parts.formStatus, el('span', { class: 'error-text', role: 'alert', text: 'Not saved: ' + error.message }));
    }
  }

  async function edit(name) {
    try {
      const conf = await OX.json('api/paths/config?name=' + q(name));
      openForm(name, conf);
    } catch (error) {
      OX.say('Could not read ' + name + ': ' + error.message, 'bad');
    }
  }

  async function remove(name) {
    if (!(await OX.confirm('Delete ' + name + '?', 'The entry leaves the table; a name it served is no longer found.', 'Delete', true))) return;
    try {
      await OX.api('api/paths/config?name=' + q(name), { method: 'DELETE' });
      OX.say('Deleted ' + name, 'ok');
      await load();
    } catch (error) {
      OX.say('Not deleted: ' + error.message, 'bad');
    }
  }

  // ---- The page ------------------------------------------------------------

  parts.entries = el('section', { 'aria-live': 'polite' });
  parts.live = el('section', {});
  parts.add = el('button', { type: 'button', class: 'primary', hidden: true, onclick: () => openForm(null, null) }, 'Add an entry');
  fill(box, parts.add, editorBox(), parts.entries, testBox(), parts.live);
  OX.ready.then(info => {
    ui.canChange = !!(info.allow && info.allow.path_changes);
    parts.add.hidden = !ui.canChange;
    ui.seen = '';
    load();
  });
  OX.every(5000, load);
})();

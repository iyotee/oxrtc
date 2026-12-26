// The list of streams: their sources, producers and viewers, live.
'use strict';

(function () {
  const { el, fill, q } = OX;
  const tbody = document.getElementById('streams');
  const filter = document.getElementById('filter');
  const summary = document.getElementById('summary');
  const empty = document.getElementById('empty');
  const rows = new Map();
  let allow = {};
  let latest = {};

  /** go2rtc's media lines, read as short codec names. */
  function codecsOf(producer) {
    if (!producer) return [];
    if (Array.isArray(producer.receivers) && producer.receivers.length) {
      return producer.receivers.map(r => {
        const c = r.codec || {};
        const name = c.codec_name || '?';
        return c.codec_type === 'audio' && c.sample_rate ? name + '/' + c.sample_rate : name;
      });
    }
    return (producer.medias || []).map(m => m.split(',').slice(2).join(',').trim() || m);
  }

  function sourceItems(name, info) {
    const sources = Array.isArray(info.sources) && info.sources.length
      ? info.sources
      : (info.producers || []).map(p => ({ url: p.url, state: p.medias ? 'running' : 'idle' }));
    const producers = info.producers || [];
    return sources.map((source, i) => {
      const producer = producers[i] && producers[i].url === source.url ? producers[i] : producers.find(p => p.url === source.url);
      const codecs = codecsOf(producer);
      const state = source.state || 'idle';
      return el('li', {},
        el('span', { class: 'badge state-' + state, title: 'Source state' }, state), ' ',
        el('code', { text: source.url }),
        codecs.length ? el('div', { class: 'muted' }, codecs.join(' · ')) : null,
        source.reads ? el('div', { class: 'muted' }, 'reads ', el('code', { text: source.reads })) : null,
        source.derived ? el('div', { class: 'muted' }, 'run by this server for its Motion JPEG readers') : null,
        source.error ? el('div', { class: 'error-text' }, source.error) : null,
        source.frames ? el('div', { class: 'muted' }, source.frames + ' frames, ' + OX.bytes(source.bytes)) : null);
    });
  }

  function viewerItems(info) {
    const consumers = info.consumers || [];
    if (!consumers.length) return [el('span', { class: 'muted' }, 'none')];
    const items = consumers.map(c => el('li', {},
      el('strong', { text: c.format_name || 'reader' }),
      c.remote_addr ? ' ' + c.remote_addr : '',
      c.user_agent ? el('div', { class: 'muted', text: c.user_agent.slice(0, 120) }) : null,
      el('div', { class: 'muted' }, (c.medias || []).join('; ')),
      el('div', { class: 'muted' }, OX.bytes(c.bytes) + ' sent' + (c.dropped ? ', ' + c.dropped + ' dropped' : ''))));
    return [el('details', { data: { key: 'viewers' } },
      el('summary', {}, consumers.length + ' viewer' + (consumers.length === 1 ? '' : 's')),
      el('ul', {}, items))];
  }

  /** Whether the stream has a place for a client that publishes (a `publisher:` source). */
  function takesPublisher(info) {
    return (info && info.sources || []).some(s => String(s.url || '').startsWith('publisher:'));
  }

  function actions(name) {
    const publish = takesPublisher(latest[name]);
    const row = el('div', { class: 'row' },
      el('a', { class: 'button small primary', href: 'stream.html?src=' + q(name) }, 'Play'),
      el('a', { class: 'button small', href: 'links.html?src=' + q(name) }, 'Links'),
      el('a', { class: 'button small', href: 'api/streams?src=' + q(name) }, 'Info'),
      publish ? el('a', { class: 'button small', href: 'publish.html?dst=' + q(name), title: 'Send this browser\'s camera, microphone or screen into the stream' }, 'Publish') : null,
      el('a', { class: 'button small', href: 'net.html?src=' + q(name) }, 'Connections'));
    if (allow.stream_changes) {
      row.append(
        el('a', { class: 'button small', href: 'add.html?name=' + q(name) }, 'Edit'),
        el('button', { type: 'button', class: 'small danger', onclick: () => remove(name) }, 'Delete'));
    }
    return row;
  }

  async function remove(name) {
    const written = allow.config_write ? ' It is removed from the configuration file too.' : ' The configuration file is not changed: the stream comes back at the next start if the file has it.';
    const sure = await OX.confirm('Delete the stream ' + name + '?', 'Its viewers are disconnected.' + written, 'Delete', true);
    if (!sure) return;
    try {
      await OX.api('api/streams?src=' + q(name), { method: 'DELETE' });
      OX.say('Stream ' + name + ' deleted', 'ok');
      refresh.now();
    } catch (error) {
      OX.say('Not deleted: ' + error.message, 'bad');
    }
  }

  function rowOf(name) {
    let row = rows.get(name);
    if (row) return row;
    const box = el('input', { type: 'checkbox', 'aria-label': 'Select ' + name, data: { name } });
    const cells = {
      pick: el('td', {}, box),
      name: el('td', { 'data-label': 'Name' }, el('a', { href: 'stream.html?src=' + q(name) }, el('strong', { text: name }))),
      sources: el('td', { 'data-label': 'Sources' }),
      viewers: el('td', { 'data-label': 'Viewers' }),
      actions: el('td', { class: 'actions', 'data-label': 'Actions' }, actions(name)),
    };
    const tr = el('tr', { data: { name } }, cells.pick, cells.name, cells.sources, cells.viewers, cells.actions);
    row = { tr, box, cells, seen: {} };
    rows.set(name, row);
    return row;
  }

  /** Writes a cell again only when what it shows changed (focus and open details kept). */
  function update(row, key, value, build) {
    const text = JSON.stringify(value);
    if (row.seen[key] === text) return;
    row.seen[key] = text;
    const cell = row.cells[key];
    const open = cell.querySelector('details[open]') !== null;
    fill(cell, key === 'sources' ? el('ul', {}, build()) : build());
    const details = cell.querySelector('details');
    if (details && open) details.open = true;
  }

  function matches(name, info, text) {
    if (!text) return true;
    text = text.toLowerCase();
    if (name.toLowerCase().includes(text)) return true;
    return (info.sources || info.producers || []).some(s => String(s.url || '').toLowerCase().includes(text));
  }

  function render() {
    const names = Object.keys(latest).sort((a, b) => a.localeCompare(b));
    const text = filter.value.trim();
    let shown = 0;
    let online = 0;
    let viewers = 0;
    const order = [];
    for (const name of names) {
      const info = latest[name] || {};
      const row = rowOf(name);
      update(row, 'sources', [info.sources, info.producers], () => sourceItems(name, info));
      update(row, 'viewers', info.consumers || [], () => viewerItems(info));
      update(row, 'actions', [takesPublisher(info), !!allow.stream_changes], () => actions(name));
      const visible = matches(name, info, text);
      row.tr.hidden = !visible;
      if (visible) shown++;
      if ((info.sources || []).some(s => OX.live(s.state))) online++;
      viewers += (info.consumers || []).length;
      order.push(row.tr);
    }
    for (const [name, row] of rows) {
      if (!(name in latest)) { row.tr.remove(); rows.delete(name); }
    }
    order.forEach((tr, i) => { if (tbody.children[i] !== tr) tbody.insertBefore(tr, tbody.children[i] || null); });
    empty.hidden = names.length > 0;
    summary.textContent = names.length + ' stream' + (names.length === 1 ? '' : 's') +
      (shown !== names.length ? ', ' + shown + ' shown' : '') + ', ' + online + ' reading a source, ' + viewers + ' viewer' + (viewers === 1 ? '' : 's');
  }

  async function load() {
    latest = await OX.json('api/streams') || {};
    render();
  }

  const refresh = OX.every(1000, load);
  document.getElementById('live').addEventListener('change', ev => {
    refresh.paused = !ev.target.checked;
    if (!refresh.paused) refresh.now();
  });
  filter.addEventListener('input', render);
  document.getElementById('select-all').addEventListener('change', ev => {
    for (const row of rows.values()) if (!row.tr.hidden) row.box.checked = ev.target.checked;
  });
  document.getElementById('play-selected').addEventListener('click', () => {
    const picked = [...rows.values()].filter(r => r.box.checked && !r.tr.hidden).map(r => r.tr.dataset.name);
    if (!picked.length) {
      OX.say('Select one stream or more first', 'bad');
      return;
    }
    const modes = [...document.querySelectorAll('input[name="mode"]:checked')].map(i => i.value);
    const url = new URL('stream.html', location.href);
    picked.forEach(name => url.searchParams.append('src', name));
    if (modes.length && modes.length < 4) url.searchParams.set('mode', modes.join(','));
    location.href = url.href;
  });

  OX.ready.then(info => {
    allow = info.allow || {};
    render();
  });
})();

// The connections: for each stream, its sources on the left and its viewers
// on the right, drawn live; the same as a list for a screen reader.
'use strict';

(function () {
  const { el, fill, q } = OX;
  const graphs = document.getElementById('graphs');
  const summary = document.getElementById('summary');
  const filter = document.getElementById('filter');
  const asked = OX.params.getAll('src').filter(Boolean);
  const NODE_W = 230;
  const NODE_H = 46;
  const GAP = 12;
  const WIDTH = 820;
  let latest = {};

  if (asked.length) {
    filter.value = asked.length === 1 ? asked[0] : '';
    const dot = new URL('api/streams.dot', location.href);
    asked.forEach(s => dot.searchParams.append('src', s));
    document.getElementById('dot').href = dot.href;
  }

  const svg = (tag, attrs, ...children) => el('svg:' + tag, attrs, ...children);

  function clip(text, max) {
    text = String(text || '');
    return text.length > max ? text.slice(0, max - 1) + '…' : text;
  }

  function node(x, y, kind, title, line, full) {
    return svg('g', { class: 'node ' + kind },
      svg('title', { text: full }),
      svg('rect', { x, y, width: NODE_W, height: NODE_H, rx: 6 }),
      svg('text', { x: x + 10, y: y + 19, text: clip(title, 32) }),
      svg('text', { x: x + 10, y: y + 36, class: 'small', text: clip(line, 36) }));
  }

  function edge(x1, y1, x2, y2, live, label) {
    const mid = (x1 + x2) / 2;
    return svg('g', {},
      svg('path', { d: 'M' + x1 + ' ' + y1 + ' C' + mid + ' ' + y1 + ' ' + mid + ' ' + y2 + ' ' + x2 + ' ' + y2, class: live ? 'live' : '' }),
      label ? svg('text', { x: mid, y: (y1 + y2) / 2 - 4, 'text-anchor': 'middle', class: 'small', text: label }) : null);
  }

  function draw(name, info) {
    const sources = (info.sources && info.sources.length ? info.sources : (info.producers || []).map(p => ({ url: p.url, state: 'running' })));
    const producers = info.producers || [];
    const consumers = info.consumers || [];
    const rows = Math.max(sources.length, consumers.length, 1);
    const height = rows * (NODE_H + GAP) + GAP;
    const centre = height / 2;
    const left = 10;
    const middle = (WIDTH - NODE_W) / 2;
    const right = WIDTH - NODE_W - 10;
    const top = count => (height - count * (NODE_H + GAP) + GAP) / 2;
    const parts = [];
    sources.forEach((source, i) => {
      const y = top(sources.length) + i * (NODE_H + GAP);
      const producer = producers.find(p => p.url === source.url) || {};
      const state = source.state || 'idle';
      parts.push(edge(left + NODE_W, y + NODE_H / 2, middle, centre, state === 'running', source.bytes ? OX.bytes(source.bytes) : ''));
      parts.push(node(left, y, state, (producer.format_name || String(source.url).split(':')[0]) + ' · ' + state,
        source.url, source.url + (source.error ? ' - ' + source.error : '')));
    });
    consumers.forEach((consumer, i) => {
      const y = top(consumers.length) + i * (NODE_H + GAP);
      parts.push(edge(middle + NODE_W, centre, right, y + NODE_H / 2, true, consumer.bytes ? OX.bytes(consumer.bytes) : ''));
      const who = [consumer.remote_addr, consumer.user_agent].filter(Boolean).join(' ');
      parts.push(node(right, y, 'consumer', consumer.format_name || 'reader', who || (consumer.medias || []).join('; '),
        (consumer.format_name || '') + ' ' + who + ' ' + (consumer.medias || []).join('; ')));
    });
    parts.push(node(middle, centre - NODE_H / 2, 'stream', name, consumers.length + ' viewer' + (consumers.length === 1 ? '' : 's'), name));
    const label = 'Stream ' + name + ': ' + sources.length + ' source' + (sources.length === 1 ? '' : 's') + ', ' + consumers.length + ' viewer' + (consumers.length === 1 ? '' : 's');
    const picture = svg('svg', { viewBox: '0 0 ' + WIDTH + ' ' + height, role: 'img', 'aria-label': label }, parts);
    const list = el('details', {}, el('summary', {}, 'As a list'),
      el('h3', {}, 'Sources'),
      el('ul', {}, sources.map(s => el('li', {}, (s.state || 'idle') + ' ', el('code', { text: s.url }), s.error ? ' - ' + s.error : ''))),
      el('h3', {}, 'Viewers'),
      consumers.length
        ? el('ul', {}, consumers.map(c => el('li', {}, [c.format_name, c.remote_addr, c.user_agent, (c.medias || []).join('; '), OX.bytes(c.bytes) + ' sent'].filter(Boolean).join(' · '))))
        : el('p', { class: 'muted' }, 'none'));
    return el('section', { class: 'graph', data: { name } },
      el('h2', {}, el('a', { href: 'stream.html?src=' + q(name) }, name)),
      picture, list);
  }

  function render() {
    const words = filter.value.trim().toLowerCase();
    const names = Object.keys(latest).sort((a, b) => a.localeCompare(b))
      .filter(name => (!asked.length || asked.includes(name) || words) && (!words || name.toLowerCase().includes(words)));
    const open = new Set([...graphs.querySelectorAll('section.graph details[open]')].map(d => d.closest('section').dataset.name));
    fill(graphs, names.map(name => {
      const section = draw(name, latest[name] || {});
      if (open.has(name)) section.querySelector('details').open = true;
      return section;
    }));
    const viewers = names.reduce((n, name) => n + ((latest[name] || {}).consumers || []).length, 0);
    summary.textContent = names.length + ' stream' + (names.length === 1 ? '' : 's') + ' shown, ' + viewers + ' viewer' + (viewers === 1 ? '' : 's');
    if (!names.length) fill(graphs, el('p', { class: 'notice' }, 'No stream to show.'));
  }

  async function load() {
    latest = await OX.json('api/streams') || {};
    render();
  }

  const refresh = OX.every(2000, load);
  filter.addEventListener('input', render);
  document.getElementById('live').addEventListener('change', ev => {
    refresh.paused = !ev.target.checked;
    if (!refresh.paused) refresh.now();
  });
})();

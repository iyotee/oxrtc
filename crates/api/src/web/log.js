// The log: GET /api/log's JSON lines (the newest megabyte), filtered by
// level and text, live; DELETE /api/log clears it.
'use strict';

(function () {
  const { el, fill } = OX;
  const box = document.getElementById('log-box');
  const LEVELS = ['trace', 'debug', 'info', 'warn', 'error'];
  const KNOWN = ['time', 'level', 'message'];

  function parse(text) {
    const lines = [];
    for (const raw of text.split('\n')) {
      if (!raw.trim()) continue;
      try { lines.push(JSON.parse(raw)); } catch (_) { lines.push({ level: 'info', message: raw }); }
    }
    return lines;
  }

  function when(time) {
    const date = new Date(time);
    if (isNaN(date)) return String(time || '');
    return date.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit', fractionalSecondDigits: 3 });
  }

  function view(info) {
    if (!info.log) {
      fill(box, el('p', { class: 'notice' }, 'This server keeps no log in memory: its log goes to its standard error only.'));
      return;
    }
    const level = el('select', { id: 'level' },
      el('option', { value: 'trace' }, 'Every level'),
      el('option', { value: 'debug' }, 'Debug and above'),
      el('option', { value: 'info' }, 'Info and above'),
      el('option', { value: 'warn' }, 'Warnings and errors'),
      el('option', { value: 'error' }, 'Errors only'));
    const text = el('input', { type: 'search', id: 'text', placeholder: 'words in the message or its fields', autocomplete: 'off' });
    const live = el('input', { type: 'checkbox', id: 'live', checked: true });
    const newest = el('input', { type: 'checkbox', id: 'newest', checked: true });
    const count = el('p', { class: 'muted', role: 'status', 'aria-live': 'polite' });
    const body = el('tbody', { id: 'log' });
    let lines = [];
    let raw = '';

    function render() {
      const floor = LEVELS.indexOf(level.value);
      const words = text.value.trim().toLowerCase();
      let shown = lines.filter(line => LEVELS.indexOf(line.level) >= floor || LEVELS.indexOf(line.level) < 0);
      if (words) shown = shown.filter(line => JSON.stringify(line).toLowerCase().includes(words));
      if (newest.checked) shown = shown.slice().reverse();
      const rows = shown.slice(0, 2000).map(line => {
        const fields = Object.keys(line).filter(k => !KNOWN.includes(k)).map(k => k + '=' + (typeof line[k] === 'string' ? line[k] : JSON.stringify(line[k])));
        return el('tr', { class: LEVELS.includes(line.level) ? line.level : '' },
          el('td', { class: 'time', 'data-label': 'Time' }, el('time', { datetime: String(line.time || ''), text: when(line.time) })),
          el('td', { class: 'level', 'data-label': 'Level', text: line.level || '' }),
          el('td', { class: 'message', 'data-label': 'Message' }, line.message || '', fields.length ? el('div', { class: 'fields', text: fields.join(' ') }) : null));
      });
      fill(body, rows);
      count.textContent = lines.length + ' line' + (lines.length === 1 ? '' : 's') + (shown.length !== lines.length ? ', ' + shown.length + ' shown' : '') + (shown.length > 2000 ? ' (the first 2000 here)' : '');
    }

    async function load() {
      const text = await (await OX.api('api/log')).text();
      if (text === raw) return;
      raw = text;
      lines = parse(text);
      render();
    }

    async function clear() {
      if (!(await OX.confirm('Clear the log?', 'The lines kept in memory are forgotten; the process\'s own output is not touched.', 'Clear', true))) return;
      try {
        await OX.api('api/log', { method: 'DELETE' });
        OX.say('Log cleared', 'ok');
        refresh.now();
      } catch (error) {
        OX.say('Not cleared: ' + error.message, 'bad');
      }
    }

    function download() {
      const url = URL.createObjectURL(new Blob([raw], { type: 'application/jsonlines' }));
      const a = el('a', { href: url, download: 'oxrtc-log.jsonl' });
      document.body.append(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    }

    level.value = 'trace';
    [level, newest].forEach(c => c.addEventListener('change', render));
    text.addEventListener('input', render);
    fill(box,
      el('div', { class: 'toolbar' },
        el('label', { class: 'inline', for: 'level' }, 'Level ', level),
        el('label', { class: 'inline', for: 'text' }, 'Filter ', text),
        el('label', { class: 'inline' }, live, 'Refresh live'),
        el('label', { class: 'inline' }, newest, 'Newest first'),
        el('span', { class: 'grow' }),
        el('button', { type: 'button', onclick: download }, 'Download'),
        el('button', { type: 'button', class: 'danger', onclick: clear }, 'Clear')),
      count,
      el('table', { class: 'log cards' },
        el('caption', { class: 'sr-only' }, 'Log lines'),
        el('thead', {}, el('tr', {}, el('th', { scope: 'col' }, 'Time'), el('th', { scope: 'col' }, 'Level'), el('th', { scope: 'col' }, 'Message'))),
        body));
    const refresh = OX.every(2000, load);
    live.addEventListener('change', () => { refresh.paused = !live.checked; if (live.checked) refresh.now(); });
  }

  OX.ready.then(view);
})();

// The configuration file: read when api.allow_config_read (or _write) lets
// the API, edited when api.allow_config_write does - checked by this
// server's own parser (POST /api/config?check) before it is saved.
'use strict';

(function () {
  const { el, fill } = OX;
  const box = document.getElementById('config-box');

  function off() {
    fill(box, el('div', { class: 'notice' },
      el('p', {}, 'The API does not read the configuration file on this server: it holds the cameras\' and the API\'s credentials.'),
      el('p', {}, 'To view it here, set ', el('code', { text: 'api.allow_config_read: true' }), ' in the file; to edit it here too, ',
        el('code', { text: 'api.allow_config_write: true' }), '. Either applies once the server starts again.')));
  }

  /** "line 3 column 7" in a parser's words, as numbers. */
  function placeOf(message) {
    const found = /line (\d+)(?:,? column (\d+))?/i.exec(message);
    return found ? { line: parseInt(found[1], 10), column: parseInt(found[2] || '1', 10) } : null;
  }

  function editor(info, text, path) {
    const writable = !!info.allow.config_write;
    const area = el('textarea', { id: 'config', spellcheck: 'false', autocomplete: 'off', autocapitalize: 'off', wrap: 'off',
      'aria-label': 'Configuration file' + (path ? ' ' + path : ''), 'aria-describedby': 'config-help', readOnly: !writable });
    area.value = text;
    const gutter = el('pre', { class: 'gutter', 'aria-hidden': 'true' });
    const status = el('div', { id: 'config-status', role: 'status', 'aria-live': 'polite' });
    let saved = text;
    const numbers = () => {
      const lines = area.value.split('\n').length;
      if (gutter.dataset.lines !== String(lines)) {
        gutter.dataset.lines = String(lines);
        gutter.textContent = Array.from({ length: lines }, (_, i) => i + 1).join('\n');
      }
      gutter.scrollTop = area.scrollTop;
    };
    const dirty = () => area.value !== saved;
    const mark = () => {
      numbers();
      saveButton && (saveButton.disabled = !dirty());
      document.title = (dirty() ? '* ' : '') + 'Configuration - oxrtc';
    };
    area.addEventListener('input', mark);
    area.addEventListener('scroll', () => { gutter.scrollTop = area.scrollTop; });

    function show(kind, message) {
      fill(status, el('p', { class: 'notice ' + kind }, message));
      const place = kind === 'bad' ? placeOf(message) : null;
      if (place) {
        const lines = area.value.split('\n');
        let at = 0;
        for (let i = 0; i < Math.min(place.line - 1, lines.length); i++) at += lines[i].length + 1;
        area.focus();
        area.setSelectionRange(at, at + (lines[place.line - 1] || '').length);
      }
    }

    async function check() {
      try {
        await OX.api('api/config?check', { method: 'POST', headers: { 'Content-Type': 'application/yaml' }, body: area.value });
        show('ok', 'This server would start from this text.');
        return true;
      } catch (error) {
        show('bad', error.message);
        return false;
      }
    }

    async function save(restart) {
      if (!(await check())) return;
      try {
        await OX.api('api/config', { method: 'POST', headers: { 'Content-Type': 'application/yaml' }, body: area.value });
        saved = area.value;
        mark();
        if (!restart) {
          show('ok', 'Saved. It applies when the server starts again' + (info.allow.restart ? ' (Save and restart does it now).' : '.'));
          return;
        }
        show('ok', 'Saved; restarting...');
        await OX.api('api/restart', { method: 'POST' });
        for (let i = 0; i < 30; i++) {
          await new Promise(resolve => setTimeout(resolve, 1000));
          try { await OX.server.refresh(); show('ok', 'Saved and restarted.'); return; } catch (_) { /* not back yet */ }
        }
        show('bad', 'Saved; the server has not answered since its restart.');
      } catch (error) {
        show('bad', 'Not saved: ' + error.message);
      }
    }

    async function revert() {
      if (dirty() && !(await OX.confirm('Read the file again?', 'What was typed here and not saved is lost.', 'Read again'))) return;
      try {
        saved = await (await OX.api('api/config')).text();
        area.value = saved;
        mark();
        show('ok', 'Read again from the file.');
      } catch (error) {
        show('bad', error.message);
      }
    }

    const saveButton = writable ? el('button', { type: 'button', class: 'primary', disabled: true, onclick: () => save(false) }, 'Save') : null;
    const download = el('button', { type: 'button', onclick: () => {
      const url = URL.createObjectURL(new Blob([area.value], { type: 'application/yaml' }));
      const a = el('a', { href: url, download: (path || 'oxrtc.yaml').split(/[\\/]/).pop() });
      document.body.append(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
    } }, 'Download');
    area.addEventListener('keydown', ev => {
      if ((ev.ctrlKey || ev.metaKey) && ev.key === 's' && writable) { ev.preventDefault(); save(false); }
    });
    addEventListener('beforeunload', ev => { if (dirty()) { ev.preventDefault(); ev.returnValue = ''; } });

    fill(box,
      el('p', { id: 'config-help', class: 'muted' },
        path ? ['The file ', el('code', { text: path }), '. '] : '',
        writable
          ? 'Check asks this server\'s own parser; Save checks again and writes the file (Ctrl+S). The API cannot change api.allow_*, api.allow_unauthenticated, rtsp.local_auth or the ffmpeg section: those stay as the file has them. Tab moves to the next control.'
          : 'Read only: api.allow_config_write is off.'),
      el('div', { class: 'toolbar' },
        writable ? el('button', { type: 'button', onclick: check }, 'Check') : null,
        saveButton,
        writable && info.allow.restart ? el('button', { type: 'button', onclick: () => save(true) }, 'Save and restart') : null,
        el('button', { type: 'button', onclick: revert }, 'Read the file again'),
        download),
      status,
      el('div', { class: 'editor' }, gutter, area));
    mark();
  }

  OX.ready.then(async info => {
    if (!info.allow || !info.allow.config_read) return off();
    try {
      const text = await (await OX.api('api/config')).text();
      editor(info, text, info.config_path);
    } catch (error) {
      fill(box, el('p', { class: 'notice bad' }, 'The file cannot be read: ' + error.message));
    }
  });
})();

// Add a stream, or edit one: its name and its sources, set with
// PUT /api/streams (only where api.allow_stream_changes lets the API).
'use strict';

(function () {
  const { el, fill, q } = OX;
  const box = document.getElementById('form-box');
  const editing = OX.params.get('name');
  const NAME = /^[A-Za-z0-9_.-]{1,128}$/;

  const examples = [
    ['rtsp://user:password@192.168.1.10:554/stream1', 'a camera over RTSP'],
    ['rtsps://user:password@camera.local/live', 'RTSP over TLS'],
    ['http://192.168.1.11/mjpeg', 'a camera\'s Motion JPEG over HTTP'],
    ['ffmpeg:camera1#video=h264', 'another stream transcoded to H.264 by FFmpeg'],
    ['ffmpeg:camera1#audio=opus', 'another stream\'s sound as Opus'],
    ['stream:camera1', 'the same media as another stream'],
    ['publisher:', 'a place for a client to publish into: this browser (Publish), FFmpeg, OBS or GStreamer over WHIP; go2rtc\'s camera1: with no source'],
  ];

  function sourceRow(list, value) {
    const index = list.children.length + 1;
    const input = el('input', { type: 'text', value: value || '', 'aria-label': 'Source ' + index, spellcheck: 'false', autocomplete: 'off', placeholder: 'rtsp://...' });
    const row = el('li', {}, input,
      el('button', { type: 'button', class: 'small', 'aria-label': 'Remove source ' + index, onclick: () => { row.remove(); relabel(list); } }, 'Remove'));
    list.append(row);
    return input;
  }

  /** One click: the stream's one source is `publisher:`, a place for a client to publish into. */
  function publisherStream(list) {
    list.replaceChildren();
    sourceRow(list, 'publisher:').focus();
  }

  /**
   * A finder's source goes into the first empty source field, or a new one;
   * the `...` of a hardware row, where the input goes, is left selected.
   */
  function useSource(list, text) {
    const empty = [...list.querySelectorAll('input')].find(i => !i.value.trim());
    const input = empty || sourceRow(list, '');
    input.value = text;
    input.focus();
    // Only a hardware row's dots, never three in a file's name.
    const dots = text.startsWith('ffmpeg:...') ? text.indexOf('...') : -1;
    if (dots >= 0) input.setSelectionRange(dots, dots + 3);
  }

  function relabel(list) {
    [...list.children].forEach((row, i) => {
      row.querySelector('input').setAttribute('aria-label', 'Source ' + (i + 1));
      row.querySelector('button').setAttribute('aria-label', 'Remove source ' + (i + 1));
    });
  }

  async function form(info) {
    if (!info.allow || !info.allow.stream_changes) {
      fill(box, el('p', { class: 'notice warn' }, 'Stream changes are turned off on this server: ',
        el('code', { text: 'api.allow_stream_changes: false' }), ' in its configuration file.'));
      return;
    }
    let sources = [''];
    let original = null;
    if (editing) {
      document.getElementById('title').textContent = 'Edit ' + editing;
      document.title = 'Edit ' + editing + ' - oxrtc';
      try {
        const stream = await OX.json('api/streams?src=' + q(editing));
        // A source this server runs for the stream (`derived`: the MJPEG
        // transcode) is not one of its own: set again, it would become one.
        const listed = (stream.sources && stream.sources.length ? stream.sources.filter(s => !s.derived) : stream.producers || []).map(s => s.url).filter(Boolean);
        if (listed.length) sources = listed;
        original = editing;
      } catch (error) {
        fill(box, el('p', { class: 'notice bad' }, 'Stream ' + editing + ' cannot be read: ' + error.message));
        return;
      }
    }
    let schemes = [];
    try { schemes = await OX.json('api/schemes'); } catch (_) { schemes = []; }

    const name = el('input', { id: 'name', type: 'text', required: true, value: editing || '', maxlength: '128', autocomplete: 'off', spellcheck: 'false', 'aria-describedby': 'name-hint' });
    const list = el('ol', { class: 'sources', id: 'sources', 'aria-describedby': 'sources-hint' });
    sources.forEach(s => sourceRow(list, s));
    const result = el('div', { id: 'result', role: 'status', 'aria-live': 'polite' });
    const save = el('button', { type: 'submit', class: 'primary' }, editing ? 'Save' : 'Add the stream');
    const written = info.allow.config_write
      ? 'It is written into the configuration file too (api.allow_config_write).'
      : 'It lasts until the server stops: the configuration file is not changed (api.allow_config_write is off).';
    const theForm = el('form', { class: 'stack', novalidate: true },
      el('div', { class: 'field' },
        el('label', { for: 'name' }, 'Name'),
        name,
        el('span', { id: 'name-hint', class: 'hint' }, 'Letters, digits, ', el('code', { text: '_' }), ', ', el('code', { text: '.' }), ' and ', el('code', { text: '-' }), ', 128 at most. The players and RTSP readers ask for it.')),
      el('div', { class: 'field' },
        el('span', { class: 'label', id: 'sources-label' }, 'Sources'),
        list,
        el('div', { class: 'row' },
          el('button', { type: 'button', class: 'small', onclick: () => sourceRow(list, '').focus() }, 'Add a source'),
          el('button', { type: 'button', class: 'small', title: 'The stream takes its picture from a client that publishes into it: this browser, FFmpeg, OBS', onclick: () => publisherStream(list) }, 'Publisher stream')),
        el('span', { id: 'sources-hint', class: 'hint' },
          'Tried in order: the first that has what a viewer asks for serves it. ',
          editing ? 'A source shown with *** keeps its password while it is left as it is. ' : '',
          schemes.length ? 'This server reads: ' + schemes.join(', ') + '.' : '')),
      OX.addFinders(text => useSource(list, text)),
      OX.addVirtual(text => useSource(list, text)),
      el('details', {}, el('summary', {}, 'Examples'),
        el('ul', {}, examples.map(([text, what]) => el('li', {}, el('code', { text }), ' - ' + what)))),
      el('p', { class: 'hint' }, written),
      el('div', { class: 'toolbar' }, save, el('a', { class: 'button', href: 'index.html' }, 'Cancel')),
      result);
    theForm.addEventListener('submit', async ev => {
      ev.preventDefault();
      const wanted = name.value.trim();
      const given = [...list.querySelectorAll('input')].map(i => i.value.trim()).filter(Boolean);
      if (!NAME.test(wanted)) {
        fill(result, el('p', { class: 'notice bad' }, 'The name may hold letters, digits, _ . and - only (128 at most).'));
        name.focus();
        return;
      }
      if (!given.length) {
        fill(result, el('p', { class: 'notice bad' }, 'Give one source at least.'));
        (list.querySelector('input') || sourceRow(list, '')).focus();
        return;
      }
      // A PUT replaces a stream of that name: never without the operator's word.
      if (wanted !== original) {
        let exists = false;
        try {
          const all = await OX.json('api/streams');
          exists = !!all && Object.prototype.hasOwnProperty.call(all, wanted);
        } catch (_) { /* the PUT says what is wrong */ }
        const replace = exists && await OX.confirm('Replace the stream ' + wanted + '?',
          'This server has a stream of this name: its sources would become these.' +
          (info.allow.config_write ? ' The configuration file is changed too.' : ''), 'Replace', true);
        if (exists && !replace) {
          fill(result, el('p', { class: 'notice warn' }, 'Not saved: a stream named ' + wanted + ' exists. Choose another name.'));
          name.focus();
          return;
        }
      }
      const url = new URL('api/streams', location.href);
      url.searchParams.set('name', wanted);
      given.forEach(s => url.searchParams.append('src', s));
      if (original && original !== wanted) url.searchParams.set('from', original);
      save.disabled = true;
      try {
        await OX.api(url.href, { method: 'PUT' });
        if (original && original !== wanted) await OX.api('api/streams?src=' + q(original), { method: 'DELETE' });
        fill(result, el('div', { class: 'notice ok' },
          el('p', {}, 'Stream ', el('strong', { text: wanted }), ' saved. '),
          el('p', { class: 'toolbar' },
            el('a', { class: 'button primary', href: 'stream.html?src=' + q(wanted) }, 'Play it'),
            given.some(s => s.startsWith('publisher:')) ? el('a', { class: 'button primary', href: 'publish.html?dst=' + q(wanted) }, 'Publish from this browser') : null,
            el('a', { class: 'button', href: 'links.html?src=' + q(wanted) }, 'Its links'),
            el('button', { type: 'button', onclick: () => check(wanted, result) }, 'Check its sources'),
            el('a', { class: 'button', href: 'index.html' }, 'All streams'))));
        original = wanted;
        history.replaceState(null, '', 'add.html?name=' + q(wanted));
        OX.say('Stream ' + wanted + ' saved', 'ok');
      } catch (error) {
        fill(result, el('p', { class: 'notice bad' }, 'Not saved: ' + error.message));
      } finally {
        save.disabled = false;
      }
    });
    fill(box, theForm);
    name.focus();
  }

  /** go2rtc's probe: opens the stream and lists the tracks it got. */
  async function check(name, result) {
    const out = el('div', { class: 'notice' }, 'Opening ' + name + ' (5 s at most)...');
    result.append(out);
    try {
      const stream = await OX.json('api/streams?src=' + q(name) + '&video=all&audio=all');
      const tracks = (stream.producers || []).flatMap(p => (p.medias || []).map(m => (p.url || '') + ': ' + m));
      const failures = (stream.sources || []).filter(s => s.error).map(s => s.url + ': ' + s.error);
      fill(out, tracks.length ? el('ul', {}, tracks.map(t => el('li', { text: t }))) : el('p', {}, 'No track yet.'),
        failures.length ? el('ul', { class: 'error-text' }, failures.map(t => el('li', { text: t }))) : null);
    } catch (error) {
      fill(out, 'The probe failed: ' + error.message);
      out.classList.add('bad');
    }
  }

  OX.ready.then(form);
})();

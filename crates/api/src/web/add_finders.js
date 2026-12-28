// The add page's finders (F16 FFAPI3): what this machine has - cameras and
// microphones, the hardware encoders FFmpeg can use, media files - listed by
// GET /api/ffmpeg/devices, /hardware and /files, each row with a "Use" that
// puts its source text into the form. Nothing here makes a stream: the form's
// PUT /api/streams does. Every name and path comes from the machine's hardware
// or its file system, so it is shown as text and never as markup.
'use strict';

(function () {
  const { el, fill } = OX;

  /** What each list is called, which key opens it and what its rows hold. */
  const KINDS = {
    devices: {
      label: 'Devices', route: 'api/ffmpeg/devices', key: 'ffmpeg.allow_devices',
      what: 'cameras and microphones', columns: ['Name', 'Info', 'Source'],
    },
    hardware: {
      label: 'Hardware', route: 'api/ffmpeg/hardware', key: 'ffmpeg.allow_devices',
      what: 'hardware encoders', columns: ['Engine', 'Status', 'Info', 'Source'],
    },
    files: {
      label: 'Files', route: 'api/ffmpeg/files', key: 'ffmpeg.allow_files',
      what: 'media files', columns: ['Name', 'Info', 'Source'],
    },
  };

  /** The words for an answer that is not a list. */
  function refusal(kind, error) {
    const spec = KINDS[kind];
    const status = error.status;
    if (status === 403) {
      return el('p', { class: 'notice warn' }, 'This server does not list its ' + spec.what + ': it is allowed by ',
        el('code', { text: spec.key }), ' in the configuration file.');
    }
    if (status === 404) return el('p', { class: 'notice' }, 'None found.');
    if (status === 503) return el('p', { class: 'notice warn' }, 'A probe is already running on the server: try again in a few seconds.');
    if (status === 504) return el('p', { class: 'notice bad' }, 'The probe took too long and was stopped.');
    return el('p', { class: 'notice bad' }, 'The list cannot be read: ' + (error.message || 'no answer'));
  }

  /** The engine and the video it encodes in a hardware row (`...#video=h264#hardware=cuda`): `cuda h264`. */
  function engine(row) {
    const url = row.url || '';
    const found = /#hardware=([^#&]*)/.exec(url);
    const video = /#video=([^#&]*)/.exec(url);
    const name = found && found[1] ? found[1] : row.name || '';
    return video && video[1] ? name + ' ' + video[1] : name;
  }

  function useButton(row, use, label) {
    return el('button', {
      type: 'button', class: 'small', 'aria-label': 'Use ' + label,
      onclick: () => use(row.url),
    }, 'Use');
  }

  function rowOf(kind, row, use) {
    const source = el('td', {}, el('code', { text: row.url || '' }));
    const actions = el('td', { class: 'actions' }, row.url ? useButton(row, use, (row.name || row.url)) : null);
    if (kind === 'hardware') {
      const ok = row.name === 'OK';
      return el('tr', { class: ok ? 'probe-ok' : 'probe-error' },
        el('th', { scope: 'row', text: engine(row) }),
        el('td', {}, el('span', { class: 'badge ' + (ok ? 'state-running' : 'state-failed'), text: ok ? 'OK' : 'ERROR' })),
        el('td', { class: ok ? '' : 'error-text', text: row.info || '' }),
        source, actions);
    }
    return el('tr', {},
      el('th', { scope: 'row', text: row.name || '' }),
      el('td', { text: row.info || '' }),
      source, actions);
  }

  /** A table of rows, with a header, a caption and a Use on each row that has a source. */
  function table(kind, rows, use) {
    const spec = KINDS[kind];
    return el('table', { class: 'finder-table' },
      el('caption', { class: 'hint', text: rows.length + ' ' + spec.what + ' found' }),
      el('thead', {}, el('tr', {}, spec.columns.concat(['']).map((name, i, all) =>
        el('th', { scope: 'col', text: name, 'aria-label': i === all.length - 1 ? 'Action' : null })))),
      el('tbody', {}, rows.map(row => rowOf(kind, row, use))));
  }

  /**
   * The finders: `use(sourceText)` puts a source into the form. Returns the
   * section to put in the page.
   */
  OX.addFinders = function (use) {
    const out = el('div', { class: 'finder-out', role: 'status', 'aria-live': 'polite' });
    const buttons = el('div', { class: 'row' });
    const added = {};
    let current = null;

    async function show(kind, refresh) {
      const spec = KINDS[kind];
      current = kind;
      Object.values(added).forEach(b => b.setAttribute('aria-pressed', String(b === added[kind])));
      out.setAttribute('aria-busy', 'true');
      fill(out, el('p', { class: 'hint', text: 'Looking for ' + spec.what + '...' }));
      try {
        const reply = await OX.json(spec.route + (refresh ? '?refresh=1' : ''));
        if (current !== kind) return;
        const rows = Array.isArray(reply && reply.sources) ? reply.sources : [];
        if (!rows.length) { fill(out, refusal(kind, { status: 404 })); return; }
        fill(out, table(kind, rows, text => { use(text); OX.say('Source filled in', 'ok'); }),
          kind === 'hardware'
            ? el('p', { class: 'hint' }, 'The three dots stand for the input: replace them with a stream name or an address. ',
              el('button', { type: 'button', class: 'small', onclick: () => show('hardware', true) }, 'Probe again'))
            : null);
      } catch (error) {
        if (current === kind) fill(out, refusal(kind, error));
      } finally {
        if (current === kind) out.removeAttribute('aria-busy');
      }
    }

    function button(kind) {
      const spec = KINDS[kind];
      const node = el('button', { type: 'button', 'aria-pressed': 'false', onclick: () => show(kind, false) }, spec.label);
      added[kind] = node;
      buttons.append(node);
      return node;
    }

    button('devices');
    button('hardware');

    // The files are offered only where the server lists some: a 403 here
    // is the usual answer and a button that always says so would be noise.
    OX.api(KINDS.files.route).then(async reply => {
      const body = await reply.json();
      if (Array.isArray(body && body.sources) && body.sources.length) button('files');
    }).catch(() => { /* not allowed, none, or an older server: no button */ });

    return el('section', { class: 'finders', 'aria-labelledby': 'finders-title' },
      el('h2', { id: 'finders-title', text: 'Find a source' }),
      el('p', { class: 'hint' }, 'What this machine has. A click puts the source into the form; nothing is opened.'),
      buttons, out);
  };
})();

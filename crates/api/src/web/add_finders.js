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

  /**
   * What this server's FFmpeg is and which inputs this build reads
   * (`GET /api/ffmpeg`), asked once; `null` when it cannot be read.
   */
  let facts = null;
  OX.ffmpegFacts = function () {
    const ask = () => OX.json('api/ffmpeg');
    // One probe runs at a time: another page's answer is a moment away.
    const later = () => new Promise(done => setTimeout(done, 1000)).then(ask);
    facts = facts || ask().catch(later).catch(() => null);
    return facts;
  };

  /** The line that says why a transcode or a clock would be refused. */
  function about(info) {
    if (!info.version) return 'FFmpeg did not answer on this server: ffmpeg: sources cannot run here.';
    const video = (info.encoders || []).filter(name => /264|265|hevc|jpeg/.test(name));
    const text = info.filters && info.filters.drawtext ? '' : ' It has no drawtext filter: #drawtext fails.';
    return 'FFmpeg ' + info.version + ' here, built with the video encoders ' + (video.join(', ') || 'none') + '.' + text;
  }

  /** The words for an answer that is not a list. */
  function refusal(kind, error) {
    const spec = KINDS[kind];
    const status = error.status;
    // A 403 that is not the file's answer is a login without the right.
    if (status === 403 && /disabled by configuration/.test(error.message)) {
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

    // The files are offered only where the file names a root and this build
    // reads a file as a source: otherwise a Use would only be refused.
    const server = el('p', { class: 'hint ffmpeg-facts' });
    OX.ffmpegFacts().then(info => {
      if (!info) return;
      server.textContent = about(info);
      if (info.inputs && info.inputs.files && info.allow && info.allow.files) button('files');
    });

    return el('section', { class: 'finders', 'aria-labelledby': 'finders-title' },
      el('h2', { id: 'finders-title', text: 'Find a source' }),
      el('p', { class: 'hint' }, 'What this machine has. A click puts the source into the form; nothing is opened.'),
      server, buttons, out);
  };
})();

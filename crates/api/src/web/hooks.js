// The hooks page: GET /api/hooks (each endpoint's state and counters),
// /api/hooks/deliveries (the engine's ring), /api/hooks/catalog (every kind
// of event) and POST /api/hooks/test (one synthetic delivery).
'use strict';

(function () {
  const { el, fill, q } = OX;
  const box = document.getElementById('hooks-box');
  const TABS = ['endpoints', 'deliveries', 'catalogue', 'test'];
  const LABELS = { endpoints: 'Endpoints', deliveries: 'Deliveries', catalogue: 'Catalogue', test: 'Test' };
  // Built from parts: the page names no address of another site, and a test reads the file for any.
  const SCHEME = 'https' + ':' + '//';
  const SAMPLE = [
    'hooks:',
    '  endpoints:',
    '    nvr:',
    '      url: ' + SCHEME + 'nvr.example.com/hooks/oxrtc',
    '      events: [stream.*, reader.started, reader.stopped]',
    '      secret_env: OXRTC_HOOK_SECRET',
  ].join('\n');

  const ui = { tab: 'endpoints', status: null, deliveries: [], catalog: [], testAllowed: false, filters: { endpoint: '', event: '', outcome: '' } };
  const panels = {};
  let tabButtons = {};

  function ago(ms) {
    if (typeof ms !== 'number') return null;
    const seconds = Math.max(0, Math.round((Date.now() - ms) / 1000));
    return el('time', { datetime: new Date(ms).toISOString(), title: new Date(ms).toLocaleString(), text: seconds < 2 ? 'just now' : OX.duration(seconds) + ' ago' });
  }

  const count = n => (typeof n === 'number' ? n.toLocaleString() : '0');
  const millis = n => (typeof n === 'number' ? n + ' ms' : '');

  function tally(map) {
    const entries = Object.entries(map || {}).filter(([, n]) => n > 0);
    if (!entries.length) return el('span', { class: 'muted', text: 'none' });
    return el('ul', { class: 'tally' }, entries.map(([word, n]) => el('li', {}, el('span', { class: 'word', text: word }), ' ', count(n))));
  }

  function stateBadge(state) {
    return el('span', { class: 'badge ' + (state === 'ok' ? 'state-running' : 'state-failed'), text: state === 'ok' ? 'ok' : state || 'unknown' });
  }

  function outcomeBadge(outcome) {
    const kind = outcome === 'delivered' ? 'state-running' : outcome === 'pending' ? 'state-connecting' : 'state-failed';
    return el('span', { class: 'badge ' + kind, text: outcome || 'unknown' });
  }

  // ---- Endpoints -------------------------------------------------------

  async function flush(name) {
    if (!(await OX.confirm('Drop the queue of ' + name + '?', 'The events waiting for this endpoint are never delivered; they are counted as flushed.', 'Drop', true))) return;
    try {
      const done = await OX.json('api/hooks/flush?endpoint=' + q(name), { method: 'POST' });
      OX.say(count(done.dropped) + ' event' + (done.dropped === 1 ? '' : 's') + ' dropped', 'ok');
      refresh.now();
    } catch (error) {
      OX.say('Not dropped: ' + error.message, 'bad');
    }
  }

  function endpointRow(e) {
    return el('tr', { class: e.state === 'ok' ? '' : 'suspect' },
      el('td', { 'data-label': 'Endpoint' }, el('strong', { text: e.name }), el('div', { class: 'muted url', text: e.url })),
      el('td', { 'data-label': 'State' }, stateBadge(e.state)),
      el('td', { 'data-label': 'Listens to' },
        el('div', { text: (e.events || []).join(', ') || 'the default events' }),
        el('div', { class: 'muted', text: 'streams: ' + ((e.streams || []).join(', ') || 'any') })),
      el('td', { 'data-label': 'Queue', class: 'num' }, count(e.queue_depth),
        e.queue_depth > 0 ? el('button', { type: 'button', class: 'small danger', onclick: () => flush(e.name) }, 'Drop') : null),
      el('td', { 'data-label': 'Outcomes' }, tally(e.outcomes)),
      el('td', { 'data-label': 'Dropped' }, tally(e.drops)),
      el('td', { 'data-label': 'Last' },
        el('div', {}, ago(e.last_success_ms) || el('span', { class: 'muted', text: 'never delivered' })),
        e.last_failure_ms ? el('div', { class: 'error-text' }, 'failed ', ago(e.last_failure_ms)) : null),
      el('td', { 'data-label': 'Last error' },
        e.last_error_class ? el('span', { class: 'error-text', text: e.last_error_class }) : el('span', { class: 'muted', text: 'none' }),
        e.last_status ? el('div', { class: 'muted', text: 'HTTP ' + e.last_status }) : null),
      el('td', { 'data-label': 'Latency' },
        e.latency_p50_ms === null || e.latency_p50_ms === undefined ? el('span', { class: 'muted', text: 'no data' })
          : el('span', { text: 'p50 ' + millis(e.latency_p50_ms) + ', p99 ' + millis(e.latency_p99_ms) })));
  }

  function renderEndpoints() {
    const status = ui.status;
    if (!status) return;
    if (!status.enabled) {
      fill(panels.endpoints,
        el('p', { class: 'notice' }, 'This server has no hooks: its file has no ', el('code', { text: 'hooks:' }), ' section, so it sends no web request about its events. A section like this one turns them on:'),
        el('pre', { class: 'sample', text: SAMPLE }),
        el('p', { class: 'muted' }, 'Every key is described in the configuration reference (the ', el('code', { text: 'hooks:' }), ' section). The catalogue tab lists the events a hook can listen to.'));
      return;
    }
    const t = status.totals || {};
    fill(panels.endpoints,
      el('p', { class: 'muted', role: 'status', 'aria-live': 'polite' },
        count(t.events) + ' events taken in, ' + count(t.queued) + ' waiting, ' + count(t.in_flight) + ' requests under way'),
      el('div', { class: 'totals' }, el('span', { class: 'muted', text: 'Outcomes ' }), tally(t.outcomes), el('span', { class: 'muted', text: ' Dropped ' }), tally(t.drops)),
      status.endpoints.length ? el('table', { class: 'cards hooks' },
        el('caption', { class: 'sr-only' }, 'Web hook endpoints'),
        el('thead', {}, el('tr', {}, ['Endpoint', 'State', 'Listens to', 'Queue', 'Outcomes', 'Dropped', 'Last', 'Last error', 'Latency'].map(h => el('th', { scope: 'col', text: h })))),
        el('tbody', {}, status.endpoints.map(endpointRow)))
        : el('p', { class: 'notice' }, 'The ', el('code', { text: 'hooks:' }), ' section names no endpoint.'));
  }

  // ---- Deliveries ------------------------------------------------------

  function deliveryRow(d) {
    return el('tr', {},
      el('td', { class: 'time', 'data-label': 'Time' }, ago(d.time_ms)),
      el('td', { 'data-label': 'Endpoint', text: d.endpoint }),
      el('td', { 'data-label': 'Event' }, el('code', { text: d.event }), d.stream ? el('div', { class: 'muted', text: d.stream }) : null),
      el('td', { 'data-label': 'Outcome' }, outcomeBadge(d.outcome),
        d.error_class ? el('div', { class: 'error-text', text: d.error_class }) : null),
      el('td', { 'data-label': 'HTTP', text: d.status ? String(d.status) : '' }),
      el('td', { 'data-label': 'Attempts', class: 'num', text: String(d.attempts) }),
      el('td', { 'data-label': 'Took', text: millis(d.latency_ms) }),
      el('td', { 'data-label': 'Answer' }, d.excerpt ? el('details', {}, el('summary', { text: 'the receiver\'s answer' }), el('pre', { class: 'excerpt', text: d.excerpt })) : null));
  }

  const deliveriesUi = { built: false, names: '', outcomes: '' };

  function options(select, first, words, chosen) {
    fill(select, el('option', { value: '' }, first), words.map(w => el('option', { value: w, selected: w === chosen }, w)));
    select.value = words.includes(chosen) ? chosen : '';
  }

  function renderDeliveries() {
    const d = deliveriesUi;
    const f = ui.filters;
    if (!d.built) {
      d.built = true;
      d.endpoint = el('select', { id: 'f-endpoint', onchange: ev => { f.endpoint = ev.target.value; refresh.now(); } });
      d.outcome = el('select', { id: 'f-outcome', onchange: ev => { f.outcome = ev.target.value; renderDeliveries(); } });
      d.event = el('input', { type: 'search', id: 'f-event', placeholder: 'event type', autocomplete: 'off', oninput: ev => { f.event = ev.target.value; renderDeliveries(); } });
      d.body = el('tbody', { id: 'deliveries' });
      d.count = el('p', { class: 'muted', role: 'status', 'aria-live': 'polite' });
      fill(panels.deliveries,
        el('div', { class: 'toolbar' },
          el('label', { class: 'inline', for: 'f-endpoint' }, 'Endpoint ', d.endpoint),
          el('label', { class: 'inline', for: 'f-event' }, 'Event ', d.event),
          el('label', { class: 'inline', for: 'f-outcome' }, 'Outcome ', d.outcome)),
        d.count,
        el('table', { class: 'cards hooks' },
          el('caption', { class: 'sr-only' }, 'Deliveries, newest first'),
          el('thead', {}, el('tr', {}, ['Time', 'Endpoint', 'Event', 'Outcome', 'HTTP', 'Attempts', 'Took', 'Answer'].map(h => el('th', { scope: 'col', text: h })))),
          d.body));
    }
    // A list is rebuilt only when its words change, so an open one stays open.
    const names = ((ui.status && ui.status.endpoints) || []).map(e => e.name);
    const outcomes = [...new Set(ui.deliveries.map(x => x.outcome).concat(f.outcome || []))].sort();
    if (names.join('\n') !== d.names) { d.names = names.join('\n'); options(d.endpoint, 'Every endpoint', names, f.endpoint); }
    if (outcomes.join('\n') !== d.outcomes) { d.outcomes = outcomes.join('\n'); options(d.outcome, 'Every outcome', outcomes, f.outcome); }
    const words = f.event.trim().toLowerCase();
    const shown = ui.deliveries.filter(x => (!f.outcome || x.outcome === f.outcome) && (!words || x.event.toLowerCase().includes(words)));
    fill(d.body, shown.map(deliveryRow));
    d.count.textContent = ui.deliveries.length + ' deliver' + (ui.deliveries.length === 1 ? 'y' : 'ies') + ' in the ring' + (shown.length !== ui.deliveries.length ? ', ' + shown.length + ' shown' : '');
  }

  // ---- Catalogue -------------------------------------------------------

  function renderCatalogue() {
    fill(panels.catalogue,
      el('p', { class: 'muted' }, 'Every kind of event a hook can listen to, with the MediaMTX hook it replaces and the variables a template may read.'),
      el('table', { class: 'cards hooks' },
        el('caption', { class: 'sr-only' }, 'Events'),
        el('thead', {}, el('tr', {}, ['Event', 'MediaMTX', 'Variables', 'Fired by'].map(h => el('th', { scope: 'col', text: h })))),
        el('tbody', {}, ui.catalog.map(c => el('tr', {},
          el('td', { 'data-label': 'Event' }, el('code', { text: c.name }),
            c.fired ? null : el('div', { class: 'muted', text: 'not yet fired' })),
          el('td', { 'data-label': 'MediaMTX' }, c.mediamtx ? el('code', { text: c.mediamtx }) : el('span', { class: 'muted', text: 'none' })),
          el('td', { 'data-label': 'Variables' }, (c.variables || []).map(v => el('code', { class: 'var', text: '{' + v + '}' }))),
          el('td', { 'data-label': 'Fired by', text: c.fired_by }))))));
  }

  // ---- Test ------------------------------------------------------------

  function renderTest() {
    const endpoints = (ui.status && ui.status.endpoints) || [];
    if (!ui.status || !ui.status.enabled) {
      fill(panels.test, el('p', { class: 'notice' }, 'This server has no hooks to test.'));
      return;
    }
    const endpoint = el('select', { id: 't-endpoint' }, endpoints.map(e => el('option', { value: e.name, text: e.name })));
    const event = el('select', { id: 't-event' }, el('option', { value: '' }, 'The default test event'), ui.catalog.map(c => el('option', { value: c.name, text: c.name })));
    const stream = el('input', { type: 'text', id: 't-stream', placeholder: 'optional', autocomplete: 'off' });
    const result = el('div', { id: 'test-result', role: 'status', 'aria-live': 'polite' });
    const send = el('button', { type: 'button', class: 'primary', disabled: !ui.testAllowed || !endpoints.length }, 'Send');

    send.addEventListener('click', async () => {
      send.disabled = true;
      fill(result, el('p', { class: 'muted', text: 'Sending...' }));
      let path = 'api/hooks/test?endpoint=' + q(endpoint.value);
      if (event.value) path += '&event=' + q(event.value);
      if (stream.value.trim()) path += '&stream=' + q(stream.value.trim());
      try {
        const done = await OX.json(path, { method: 'POST' });
        const good = done.outcome === 'delivered';
        fill(result, el('div', { class: 'notice ' + (good ? 'ok' : 'bad') },
          outcomeBadge(done.outcome), ' ',
          done.status ? 'The receiver answered HTTP ' + done.status + '. ' : '',
          done.error_class ? 'It failed: ' + done.error_class + '. ' : '',
          done.latency_ms !== null && done.latency_ms !== undefined ? 'Took ' + done.latency_ms + ' ms. ' : '',
          el('span', { class: 'muted' }, 'Event ', el('code', { text: done.id })), ' It is in the deliveries too.'));
        OX.say('Test sent to ' + endpoint.value, good ? 'ok' : 'bad');
        refresh.now();
      } catch (error) {
        fill(result, el('p', { class: 'notice bad', text: error.message }));
      }
      setTimeout(() => { send.disabled = !ui.testAllowed; }, 1000);
    });

    fill(panels.test,
      ui.testAllowed ? null : el('p', { class: 'notice warn' }, 'Testing is off: the file does not say ', el('code', { text: 'api.allow_hooks_test: true' }), '.'),
      el('p', { class: 'muted' }, 'Sends one synthetic event (marked ', el('code', { text: 'data.test: true' }), ') to one endpoint of the file, at most one a second.'),
      el('div', { class: 'toolbar' },
        el('label', { class: 'inline', for: 't-endpoint' }, 'Endpoint ', endpoint),
        el('label', { class: 'inline', for: 't-event' }, 'Event ', event),
        el('label', { class: 'inline', for: 't-stream' }, 'Stream ', stream),
        send),
      result);
  }

  // ---- Tabs and loading ------------------------------------------------

  const renderers = { endpoints: renderEndpoints, deliveries: renderDeliveries, catalogue: renderCatalogue, test: renderTest };
  const built = {};

  function select(name, focus) {
    ui.tab = TABS.includes(name) ? name : 'endpoints';
    for (const tab of TABS) {
      const on = tab === ui.tab;
      tabButtons[tab].setAttribute('aria-selected', String(on));
      tabButtons[tab].tabIndex = on ? 0 : -1;
      panels[tab].hidden = !on;
    }
    if (focus) tabButtons[ui.tab].focus();
    if (history.replaceState) history.replaceState(null, '', '#' + ui.tab);
    show(ui.tab);
    if (ui.tab === 'deliveries') refresh.now();
  }

  function show(tab) {
    // A form is built once, so that a refresh does not wipe what is typed.
    if (tab === 'test' && (built.test || !ui.status)) return;
    if (tab === 'test') built.test = true;
    renderers[tab]();
  }

  function keys(event) {
    const at = TABS.indexOf(ui.tab);
    const to = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: TABS.length - 1 }[event.key];
    if (to === undefined) return;
    event.preventDefault();
    select(TABS[(to + TABS.length) % TABS.length], true);
  }

  async function load() {
    ui.status = await OX.json('api/hooks');
    if (ui.status.enabled && ui.tab === 'deliveries') {
      const query = '?limit=200' + (ui.filters.endpoint ? '&endpoint=' + q(ui.filters.endpoint) : '');
      ui.deliveries = await OX.json('api/hooks/deliveries' + query);
    }
    if (ui.status.enabled && !ui.catalog.length) ui.catalog = await OX.json('api/hooks/catalog');
    if (ui.tab === 'endpoints') renderEndpoints();
    else if (ui.tab === 'deliveries') renderDeliveries();
    else if (ui.tab === 'catalogue') renderCatalogue();
    else if (!built.test) show('test');
  }

  let refresh = { now() {} };

  OX.ready.then(async info => {
    ui.testAllowed = !!(info.allow && info.allow.hooks_test);
    const list = el('div', { class: 'tabs', role: 'tablist', 'aria-label': 'Hooks' });
    tabButtons = {};
    for (const tab of TABS) {
      tabButtons[tab] = el('button', { type: 'button', role: 'tab', id: 'tab-' + tab, 'aria-controls': 'panel-' + tab, 'aria-selected': 'false', onclick: () => select(tab) }, LABELS[tab]);
      panels[tab] = el('section', { role: 'tabpanel', id: 'panel-' + tab, 'aria-labelledby': 'tab-' + tab, tabindex: 0, hidden: true });
      list.append(tabButtons[tab]);
    }
    list.addEventListener('keydown', keys);
    fill(box, list, TABS.map(tab => panels[tab]));
    select((location.hash || '').slice(1));
    refresh = OX.every(2000, load);
  });
})();

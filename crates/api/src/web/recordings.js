// The recordings page: pick a stream and a day, see what is recorded on a
// timeline, click a time to play it, drag to choose a clip and download it.
// Everything shown is built by `textContent`: a stream's name is whatever its
// owner typed, and never reaches the page as markup.
'use strict';

(function () {
  const { el, fill, q } = OX;
  const R = OXRec;
  const root = document.getElementById('recordings');
  /** How often the page asks again what is recorded, while it is shown. */
  const REFRESH_MS = 5000;
  /** The most pages of a long answer the page follows (a page holds `playback.max_entries`). */
  const MAX_PAGES = 50;

  const state = {
    streams: [], // [{name, recording, bytes, segmentCount, first, last}]
    stream: null,
    day: R.dayOf(Date.now()),
    spans: [],
    cursor: null, // the instant playing, or chosen
    clip: null, // {start, end}
    loadStart: null, // what the player's time 0 is, in wall time
    loadEnd: null, // where what it was given stops
    stopAt: null, // where playing a clip stops
    fitted: false, // the view was fitted to this day's spans
  };

  const can = document.createElement('video');
  const player = R.pickPlayer(type => can.canPlayType(type));

  // ---- the page's parts, made once ------------------------------------------------------------
  const picker = el('select', { id: 'stream', 'aria-label': 'Stream' });
  const dayInput = el('input', { id: 'day', type: 'date', 'aria-label': 'Day' });
  const status = el('p', { class: 'rec-state', role: 'status' });
  const video = el('video', { playsinline: true, preload: 'auto', 'aria-label': 'Recording' });
  const clock = el('span', { class: 'rec-clock mono', 'aria-live': 'off' }, '--:--:--');
  const playButton = el('button', { type: 'button', class: 'primary', disabled: true }, 'Play');
  const muteButton = el('button', { type: 'button' }, 'Mute');
  const speed = el('select', { 'aria-label': 'Speed' }, ['0.5', '1', '2', '4', '8'].map(rate => el('option', { value: rate, selected: rate === '1' }, rate + 'x')));
  const clipBox = el('section', { class: 'rec-clip card', 'aria-labelledby': 'clip-title' });
  const timeline = OXRecTimeline.create({
    seek: t => play(t),
    cursor: t => { setCursor(t); },
    clip: (a, b) => setClip(a, b),
    view: () => {},
  });

  function say(message, kind) { OX.say(message, kind || 'bad'); }

  /** The words of an error answer: the server writes `{"status":"error","error":"..."}` for a refusal. */
  function words(text) {
    try { return String(JSON.parse(text).error || text); } catch (_) { return text; }
  }

  // ---- what the server has --------------------------------------------------------------------
  /**
   * The spans a `list` gives for the shown day, as many pages as it takes
   * (`Link: rel="next"` says there is another; the page asks for it by its own
   * offset, as the link repeats the stream's name unescaped).
   */
  async function listAll(stream, day) {
    const items = [];
    // A day outside what the stream has recorded is not asked for: the server answers it with a 404 the console would show.
    const known = state.streams.find(s => s.name === stream);
    if (known && Number.isFinite(known.first) && Number.isFinite(known.last) && (day.end <= known.first || (!known.recording && day.start > known.last))) return items;
    for (let n = 0; n < MAX_PAGES; n++) {
      const response = await OX.api('api/recordings/list?' + R.listQuery(stream, day.start, day.end) + (items.length ? '&offset=' + items.length : ''));
      const body = await response.json();
      if (!Array.isArray(body) || !body.length) break;
      items.push(...body);
      if (!/rel="?next"?/.test(response.headers.get('Link') || '')) break;
    }
    return items;
  }

  async function loadStreams() {
    const items = [];
    let count = 1;
    for (let page = 0; page < count && page < 10; page++) {
      const body = await OX.json('api/recordings?itemsPerPage=1000&page=' + page);
      count = body.pageCount || 0;
      items.push(...(body.items || []));
    }
    state.streams = items.map(item => ({
      name: String(item.name), recording: !!item.recording, bytes: Number(item.bytes) || 0,
      count: Number(item.segmentCount) || (item.segments || []).length,
      first: R.parseTime(item.first), last: R.parseTime(item.last),
    }));
  }

  async function loadSpans() {
    const { stream, day } = state;
    let spans = [];
    if (stream) {
      try {
        spans = R.spans(await listAll(stream, day));
      } catch (error) {
        // MediaMTX's word for an empty range is a 404: nothing is recorded that day.
        if (!(error instanceof OX.ApiError && error.status === 404)) throw error;
      }
    }
    // The visitor may have chosen another stream or day while this was asked.
    if (stream === state.stream && day === state.day) state.spans = spans;
  }

  // ---- drawing --------------------------------------------------------------------------------
  function describe() {
    const s = state.streams.find(x => x.name === state.stream);
    if (!s) return fill(status, 'Nothing is recorded for this stream.');
    const parts = [];
    if (s.recording) parts.push(el('span', { class: 'live', text: 'recording now' }));
    parts.push(s.count + ' file' + (s.count === 1 ? '' : 's'), OX.bytes(s.bytes));
    if (Number.isFinite(s.first) && Number.isFinite(s.last)) parts.push('from ' + new Date(s.first).toLocaleString() + ' to ' + new Date(s.last).toLocaleString());
    fill(status, el('strong', { text: s.name }), ' · ', parts.flatMap((part, i) => (i ? [' · ', part] : [part])));
  }

  function drawTimeline() {
    const day = R.dayText(state.day.start);
    timeline.setSpans(state.spans, state.stream ? 'Nothing is recorded on ' + day : '');
    const today = state.day.start <= Date.now() && Date.now() < state.day.end;
    timeline.setNow(today ? Date.now() : null);
  }

  function drawClip() {
    const c = state.clip;
    const download = c ? el('a', { class: 'button primary', href: R.getUrl(state.stream, c.start, c.end - c.start, R.clipName(state.stream, c.start)), download: R.clipName(state.stream, c.start) }, 'Download')
      : el('button', { type: 'button', class: 'primary', disabled: true }, 'Download');
    const set = (label, which) => el('button', { type: 'button', class: 'small', disabled: state.cursor === null, onclick: () => {
      const t = Math.round(state.cursor);
      setClip(which === 'start' ? t : (c ? c.start : t - 10000), which === 'end' ? t : (c ? c.end : t + 10000));
    } }, label);
    fill(clipBox,
      el('h2', { id: 'clip-title', text: 'Clip' }),
      c ? el('dl', {},
        el('dt', { text: 'From' }), el('dd', { text: new Date(c.start).toLocaleString() }),
        el('dt', { text: 'To' }), el('dd', { text: new Date(c.end).toLocaleString() }),
        el('dt', { text: 'Length' }), el('dd', { text: R.length(c.end - c.start) }))
        : el('p', { class: 'muted', text: 'Drag on the timeline to choose a clip, then move its handles (left and right arrows, shift for ten seconds).' }),
      el('div', { class: 'row' },
        c ? el('button', { type: 'button', onclick: () => play(c.start, c.end) }, 'Play the clip') : null,
        set('Start at the cursor', 'start'), set('End at the cursor', 'end'), download,
        c ? el('button', { type: 'button', onclick: () => setClip(null) }, 'Clear') : null));
  }

  function drawPicker() {
    fill(picker, state.streams.map(s => el('option', { value: s.name, selected: s.name === state.stream }, s.name + (s.recording ? ' (recording)' : ''))));
  }

  // ---- state changes --------------------------------------------------------------------------
  function remember() {
    if (!state.stream) return;
    history.replaceState(null, '', 'recordings.html?src=' + q(state.stream) + '&day=' + R.dayText(state.day.start));
  }

  function setCursor(t) {
    state.cursor = t;
    timeline.setCursor(t);
    clock.textContent = t === null ? '--:--:--' : R.clock(t, true);
    drawClipButtons();
  }

  function drawClipButtons() {
    for (const button of clipBox.querySelectorAll('button.small')) button.disabled = state.cursor === null;
  }

  function setClip(a, b) {
    state.clip = a === null || a === undefined ? null : R.clip(a, b, state.spans);
    timeline.setClip(state.clip);
    drawClip();
  }

  /** Fits the view to what is recorded the day shown, so that a three-minute recording is not a dot on twenty-four hours. */
  function fit() {
    const first = state.spans[0];
    const last = state.spans[state.spans.length - 1];
    if (!first) return timeline.reset();
    const pad = Math.max(30000, (last.end - first.start) * 0.08);
    timeline.setView({ start: first.start - pad, end: last.end + pad });
  }

  async function refresh(fitView) {
    await loadStreams();
    drawPicker();
    describe();
    await loadSpans();
    drawTimeline();
    if (fitView) fit();
    playButton.disabled = !state.spans.length || !player;
  }

  async function choose(name, day) {
    state.stream = name;
    state.day = day;
    state.cursor = null;
    stop();
    setClip(null);
    setCursor(null);
    dayInput.value = R.dayText(day.start);
    timeline.setBounds(day);
    try {
      await refresh(true);
    } catch (error) {
      // The server's own words (a name it refuses, a store it cannot read), shown as text.
      state.spans = [];
      timeline.setSpans([], 'Cannot read the recordings of this stream');
      say(words(error.message));
    }
    remember();
  }

  // ---- playing --------------------------------------------------------------------------------
  function stop() {
    video.pause();
    video.removeAttribute('src');
    video.load();
    state.loadStart = null;
    state.stopAt = null;
    playButton.textContent = 'Play';
  }

  /** Plays from `t` (the next recorded instant when `t` is in a gap); `until` stops there. */
  function play(t, until) {
    if (!player) return say('This browser does not play H.264 in MP4. Choose a clip and download it.');
    const from = R.playFrom(state.spans, t);
    if (!from) return say('Nothing is recorded after ' + R.clock(t, true) + '.', 'warn');
    if (from.at !== t) OX.say('Nothing is recorded at ' + R.clock(t, true) + '; playing from ' + R.clock(from.at, true) + '.', 'warn');
    const end = until ? Math.min(until, from.end) : from.end;
    const length = R.requestLength(from.at, end);
    state.loadStart = from.at;
    state.loadEnd = from.at + length;
    state.stopAt = until || null;
    setCursor(from.at);
    timeline.reveal(from.at);
    video.src = R.getUrl(state.stream, from.at, length);
    video.playbackRate = Number(speed.value);
    video.play().catch(() => { /* the error event says why */ });
    playButton.textContent = 'Pause';
  }

  function position() {
    return state.loadStart === null ? state.cursor : state.loadStart + video.currentTime * 1000;
  }

  /** What the server said when the browser could not play: its own words, else the browser's. */
  async function explain(url) {
    try {
      const response = await fetch(url, { credentials: 'same-origin', cache: 'no-store', headers: { Range: 'bytes=0-0' } });
      if (!response.ok) return words((await response.text()).trim() || 'HTTP ' + response.status);
      await response.body.cancel();
    } catch (error) { return String(error && error.message ? error.message : error); }
    return 'the browser could not decode it';
  }

  video.addEventListener('timeupdate', () => {
    if (state.loadStart === null) return;
    const t = position();
    setCursor(t);
    if (state.stopAt !== null && t >= state.stopAt) { video.pause(); stop(); }
  });

  video.addEventListener('ended', async () => {
    if (state.loadStart === null) return;
    const reached = state.loadEnd;
    const stopAt = state.stopAt;
    // What is recorded may have grown while this played: ask before deciding there is nothing more.
    try { await loadSpans(); drawTimeline(); } catch (_) { /* the spans it had */ }
    if (stopAt !== null && reached >= stopAt) return stop();
    const next = R.playFrom(state.spans, reached);
    if (!next) return stop();
    play(next.at, stopAt || undefined);
  });

  video.addEventListener('error', async () => {
    if (!video.getAttribute('src')) return;
    const why = await explain(video.getAttribute('src'));
    say('The recording does not play: ' + why);
    stop();
  });

  playButton.addEventListener('click', () => {
    if (state.loadStart !== null && !video.paused) { video.pause(); playButton.textContent = 'Resume'; return; }
    if (state.loadStart !== null && video.paused) { video.play().catch(() => {}); playButton.textContent = 'Pause'; return; }
    const first = state.cursor === null ? (state.spans[0] ? state.spans[0].start : null) : state.cursor;
    if (first !== null) play(first);
  });
  muteButton.addEventListener('click', () => { video.muted = !video.muted; muteButton.textContent = video.muted ? 'Unmute' : 'Mute'; });
  speed.addEventListener('change', () => { video.playbackRate = Number(speed.value); });

  // ---- the page -------------------------------------------------------------------------------
  const days = days => () => choose(state.stream, R.dayOf(R.addDays(state.day.start, days)));
  picker.addEventListener('change', () => {
    const s = state.streams.find(x => x.name === picker.value);
    choose(picker.value, s && Number.isFinite(s.last) ? R.dayOf(s.last - 1) : state.day);
  });
  dayInput.addEventListener('change', () => {
    const start = R.dayStart(dayInput.value);
    if (Number.isFinite(start)) choose(state.stream, R.dayOf(start));
  });

  function build() {
    const button = (text, onclick) => el('button', { type: 'button', class: 'small', onclick }, text);
    fill(root,
      el('div', { class: 'rec-bar' },
        el('label', { for: 'stream' }, 'Stream'), picker,
        el('label', { for: 'day' }, 'Day'), button('Previous day', days(-1)), dayInput, button('Next day', days(1)),
        button('Today', () => choose(state.stream, R.dayOf(Date.now()))),
        el('span', { class: 'grow' }),
        button('Zoom out', () => timeline.zoom(2)), button('Zoom in', () => timeline.zoom(0.5)), button('Whole day', () => timeline.reset()), button('Fit to the recordings', fit)),
      status,
      timeline.node,
      player ? null : el('p', { class: 'notice warn' }, 'This browser does not play H.264 in MP4: the timeline works, a clip downloads, and a player such as VLC plays it.'),
      el('div', { class: 'rec-player' }, video,
        el('div', { class: 'row' }, playButton, muteButton, el('label', {}, 'Speed '), speed, clock)),
      clipBox);
    drawClip();
  }

  async function start() {
    build();
    try {
      await loadStreams();
    } catch (error) {
      fill(root, el('p', { class: 'notice bad' }, 'The server does not answer for recordings: ' + error.message));
      return;
    }
    if (!state.streams.length) {
      fill(root, el('p', { class: 'notice' }, 'Nothing is recorded yet. The ', el('code', { text: 'record:' }), ' section of the configuration turns recording on; see ', el('a', { href: 'config.html' }, 'Configuration'), '.'));
      return;
    }
    const asked = OX.params.get('src');
    const known = state.streams.find(s => s.name === asked)
      || state.streams.find(s => s.recording) || state.streams[0];
    const dayAsked = R.dayStart(OX.params.get('day') || '');
    const newest = known.recording ? Date.now() : (Number.isFinite(known.last) ? known.last - 1 : Date.now());
    document.title = 'Recordings - oxrtc';
    await choose(known.name, R.dayOf(Number.isFinite(dayAsked) ? dayAsked : newest));
    OX.every(REFRESH_MS, async () => {
      // A day in the past does not change; today's, and the live state, do.
      if (state.loadStart !== null && !video.paused) { await loadStreams(); describe(); drawPicker(); }
      else await refresh(false);
      timeline.setNow(state.day.start <= Date.now() && Date.now() < state.day.end ? Date.now() : null);
    });
  }

  start().catch(error => say('The recordings page failed: ' + error.message));
})();

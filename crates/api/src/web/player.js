// The player: WebRTC, then MSE, then HLS, then MJPEG, by what this browser
// can do (session.js); the operator may force one. Several `src` play side
// by side, with go2rtc's `stream.html` query: `src` repeated, the n-th
// `mode` (one mode or a comma list of them in order) the n-th `src`'s.
'use strict';

(function () {
  const { el, fill, q } = OX;
  const { Session, MODES, NAMES, unsupported, codecs, hlsEngine } = window.OXSession;

  /** One stream on the page. */
  class Player {
    constructor(src, asked) {
      this.src = src;
      this.modes = asked.modes.length > 1 ? asked.modes : MODES;
      this.forced = asked.modes.length === 1 ? asked.modes[0] : null;
      /** go2rtc's `webrtc/tcp`: the server's UDP candidates left out. */
      this.tcp = asked.tcp;
      /**
       * Whether `src` may be played: a stream of this server, or a source the
       * operator chose to play on this page (`confirmSource`).
       */
      this.allowed = false;
      this.session = null;
      this.generation = 0;
      this.failures = 0;
      this.retry = null;
      this.build();
    }

    build() {
      const src = this.src;
      this.video = el('video', { playsinline: true, autoplay: true, 'aria-label': 'Live picture of ' + src });
      this.video.muted = true;
      this.img = el('img', { alt: 'Live picture of ' + src, hidden: true });
      this.overlay = el('span', { class: 'overlay', hidden: true });
      this.select = el('select', { 'aria-label': 'Mode of ' + src, onchange: () => { this.forced = this.select.value || null; this.run(); } },
        el('option', { value: '' }, 'Automatic'),
        MODES.map(m => el('option', { value: m }, NAMES[m] + (unsupported[m] ? ' (not detected here)' : ''))));
      this.select.value = this.forced || '';
      this.status = el('p', { class: 'status', role: 'status', 'aria-live': 'polite' }, 'Starting...');
      this.notes = el('ul', { class: 'notes' });
      this.sound = el('button', { type: 'button', class: 'small', 'aria-pressed': 'false', onclick: () => this.toggleSound() }, 'Sound off');
      this.power = el('button', { type: 'button', class: 'small', onclick: () => (this.session || this.retry ? this.stop(true) : this.run()) }, 'Stop');
      const fullscreen = el('button', { type: 'button', class: 'small', onclick: () => this.figure.requestFullscreen && this.figure.requestFullscreen().catch(() => {}) }, 'Full screen');
      this.talk = window.OXTalk.attach(src);
      this.figure = el('figure', { class: 'player', data: { src, state: 'starting' } },
        el('div', { class: 'screen' }, this.video, this.img, this.overlay),
        el('figcaption', {},
          el('div', { class: 'head' }, el('h2', { text: src }), this.select),
          this.status,
          this.notes,
          this.controls = el('div', { class: 'controls' },
            this.power, this.sound, this.talk.button, fullscreen,
            el('a', { class: 'button small', href: 'api/frame.jpeg?src=' + q(src), target: '_blank', rel: 'noopener' }, 'Snapshot'),
            el('a', { class: 'button small', href: 'links.html?src=' + q(src) }, 'Links')),
          this.talk.row));
      this.video.addEventListener('resize', () => this.describe());
    }

    toggleSound() {
      this.video.muted = !this.video.muted;
      if (!this.video.muted) this.video.play().catch(() => {});
      this.sound.textContent = this.video.muted ? 'Sound off' : 'Sound on';
      this.sound.setAttribute('aria-pressed', String(!this.video.muted));
    }

    note(text) {
      this.notes.append(el('li', { text }));
      while (this.notes.children.length > 6) this.notes.firstChild.remove();
    }

    stop(byHand) {
      this.generation++;
      if (this.retry) { clearTimeout(this.retry); this.retry = null; }
      if (this.session) { this.session.stop(); this.session = null; }
      if (byHand) {
        this.figure.dataset.state = 'stopped';
        this.overlay.hidden = true;
        this.status.textContent = 'Stopped.';
        this.power.textContent = 'Play';
      }
    }

    describe() {
      const session = this.session;
      if (!session) return;
      const name = NAMES[session.mode];
      const how = this.forced ? 'chosen by hand' : 'the first of ' + this.modes.map(m => NAMES[m]).join(', ') + ' this browser can play';
      const size = session.mode === 'mjpeg'
        ? ''
        : this.video.videoWidth ? ' · ' + this.video.videoWidth + ' × ' + this.video.videoHeight : '';
      fill(this.status, 'Playing with ', el('span', { class: 'mode-tag', text: name }), ' (' + how + ')',
        ' · first picture after ' + session.firstPictureMs + ' ms' + size + (session.detail ? ' · ' + session.detail : ''));
      this.overlay.textContent = name;
      this.overlay.hidden = false;
    }

    /**
     * Plays `src` once it is known to name a stream of this server. Any
     * other `src` is a source the server would start reading for this page
     * (go2rtc's GetOrPatch on /api/ws and frame.jpeg): a link of another site
     * to this page must not make the server read an address of its choosing
     * (`crate::cross_site` refuses the same from that site's own requests),
     * so the operator is asked first, on this page.
     */
    async open(allow) {
      // The whole list (a 404 of one name would be a console error).
      let found = false;
      try {
        const all = await OX.json('api/streams');
        found = !!all && Object.prototype.hasOwnProperty.call(all, this.src);
      } catch (error) {
        this.figure.dataset.state = 'failed';
        this.status.textContent = 'The server did not answer: ' + error.message;
        return;
      }
      if (found) {
        this.allowed = true;
        this.run();
        return;
      }
      this.figure.dataset.state = 'unknown';
      this.controls.hidden = true;
      this.select.disabled = true;
      const canSet = !!(allow && allow.stream_changes) && this.src.includes(':');
      fill(this.status,
        el('span', {}, 'This server has no stream named ', el('code', { text: this.src }), '. '),
        canSet
          ? el('span', {}, 'Playing it makes the server read this source as a new stream, as go2rtc\'s player does; ' +
            'it is asked here because a link of any site can open this page. ')
          : el('span', {}, 'Pick one on the ', el('a', { href: 'index.html' }, 'Streams'), ' page.'),
        canSet
          ? el('button', { type: 'button', class: 'primary', onclick: () => this.confirmSource() }, 'Play this source')
          : null);
    }

    /** The operator chose to play a source that names no stream. */
    confirmSource() {
      this.allowed = true;
      this.controls.hidden = false;
      this.select.disabled = false;
      this.run();
    }

    async run() {
      if (!this.allowed) return;
      this.stop(false);
      const generation = this.generation;
      this.power.textContent = 'Stop';
      this.figure.dataset.state = 'starting';
      delete this.figure.dataset.mode;
      this.overlay.hidden = true;
      const order = this.forced ? [this.forced] : this.modes.filter(m => !unsupported[m]);
      if (!this.forced) {
        for (const mode of this.modes) if (unsupported[mode]) this.note(NAMES[mode] + ' skipped: ' + unsupported[mode]);
      }
      for (const mode of order) {
        this.status.textContent = 'Starting ' + NAMES[mode] + '...';
        const session = new Session(this, mode);
        try {
          await session.start();
        } catch (error) {
          session.stop();
          if (generation !== this.generation) return;
          this.note(NAMES[mode] + ': ' + error.message);
          continue;
        }
        if (generation !== this.generation) { session.stop(); return; }
        this.session = session;
        this.failures = 0;
        this.figure.dataset.mode = mode;
        this.figure.dataset.state = 'playing';
        this.describe();
        session.failed.then(error => {
          if (this.session !== session) return;
          this.note(NAMES[mode] + ' stopped: ' + error.message);
          this.again(generation);
        });
        return;
      }
      if (generation !== this.generation) return;
      this.figure.dataset.state = 'failed';
      this.status.textContent = 'No way to play this stream here yet; trying again.';
      this.again(generation);
    }

    /** Starts again after a pause that grows with each failure (15 s at most). */
    again(generation) {
      if (generation !== this.generation) return;
      if (this.session) { this.session.stop(); this.session = null; }
      this.figure.dataset.state = 'waiting';
      const delay = Math.min(15000, 1000 * 2 ** this.failures++);
      this.status.textContent = 'Starting again in ' + Math.round(delay / 1000) + ' s...';
      this.retry = setTimeout(() => { this.retry = null; if (generation === this.generation) this.run(); }, delay);
    }
  }

  /**
   * One of go2rtc's `mode` values: its modes in order (comma separated).
   * go2rtc's `webrtc/tcp` is WebRTC over TCP only; its `mp4` (keyframes
   * shown one by one, for a browser without MSE or HLS) is played as MJPEG,
   * the same pictures at the camera's rate.
   */
  function modesOf(value) {
    let tcp = false;
    const asked = String(value || '').split(',').map(v => v.trim().toLowerCase()).map(v => {
      if (v === 'webrtc/tcp') { tcp = true; return 'webrtc'; }
      return v === 'mp4' ? 'mjpeg' : v;
    }).filter(v => MODES.includes(v));
    return { modes: [...new Set(asked)], tcp };
  }

  const players = [];
  window.OXPlayers = players;

  function start() {
    const box = document.getElementById('players');
    const sources = OX.params.getAll('src').filter(Boolean);
    // go2rtc's stream.html: the n-th `mode` is the n-th `src`'s; more modes
    // than sources play the first source once more for each, more sources
    // than modes play the others in the first mode.
    const modeValues = OX.params.getAll('mode');
    if (!modeValues.length) modeValues.push('');
    const support = MODES.filter(m => !unsupported[m]).map(m => {
      if (m === 'mse') return 'MSE (' + codecs.join(', ') + ')';
      if (m === 'hls') return 'HLS (' + (hlsEngine === 'native' ? 'its own' : 'over MSE') + ')';
      return NAMES[m];
    });
    document.getElementById('support').textContent = 'This browser can play: ' + support.join(', ') + '.';
    if (!sources.length) {
      fill(box, el('p', { class: 'notice' }, 'No stream named. Pick one on the ', el('a', { href: 'index.html' }, 'Streams'), ' page.'));
      return;
    }
    while (modeValues.length > sources.length) sources.push(sources[0]);
    while (sources.length > modeValues.length) modeValues.push(modeValues[0]);
    const asked = modeValues.map(modesOf);
    const forcedOf = a => (a.modes.length === 1 ? a.modes[0] : '');
    const forced = asked.every(a => forcedOf(a) === forcedOf(asked[0])) ? forcedOf(asked[0]) : '';
    // go2rtc's `width` (each player's least width) and `background=false`
    // (players stop while the page is hidden).
    const width = OX.params.get('width');
    if (width && /^\d{1,4}(\.\d{1,2})?(px|em|rem|%|vw)$/.test(width)) {
      box.style.gridTemplateColumns = 'repeat(auto-fit, minmax(min(100%, ' + width + '), 1fr))';
    }
    if (OX.params.get('background') === 'false') {
      document.addEventListener('visibilitychange', () => {
        for (const player of players) {
          if (document.hidden) player.stop(false);
          else if (player.figure.dataset.state !== 'stopped') player.run();
        }
      });
    }
    document.title = sources.join(', ') + ' - oxrtc';
    document.getElementById('title').textContent = sources.length === 1 ? sources[0] : sources.length + ' streams';
    box.classList.toggle('single', sources.length === 1);
    sources.forEach((src, i) => {
      const player = new Player(src, asked[i]);
      players.push(player);
      box.append(player.figure);
      OX.ready.then(info => player.open(info.allow));
    });
    const all = document.getElementById('mode-all');
    all.value = forced || '';
    all.addEventListener('change', () => {
      const url = new URL(location.href);
      if (all.value) url.searchParams.set('mode', all.value);
      else url.searchParams.delete('mode');
      history.replaceState(null, '', url.href);
      for (const player of players) {
        player.forced = all.value || null;
        player.select.value = all.value;
        player.run();
      }
    });
  }

  addEventListener('pagehide', () => players.forEach(p => p.stop(false)));
  start();
})();

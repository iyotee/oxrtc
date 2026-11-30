// The player: WebRTC, then MSE, then HLS, then MJPEG, by what this browser
// can do (detected, never read from its User-Agent); the operator may force
// one. Several `src` play side by side (go2rtc's `stream.html` query:
// `src` repeated, `mode` one mode or a comma list of them in order).
'use strict';

(function () {
  const { el, fill, q } = OX;
  const MODES = ['webrtc', 'mse', 'hls', 'mjpeg'];
  const NAMES = { webrtc: 'WebRTC', mse: 'MSE', hls: 'HLS', mjpeg: 'MJPEG' };
  /** How long a mode may take to show its first picture: a camera behind a transcode can take 20 s. */
  const FIRST_PICTURE_MS = 30000;
  /** The most bytes MSE may hold waiting for the browser before it starts again. */
  const MSE_BACKLOG = 16 * 1024 * 1024;
  const MSE_CANDIDATES = ['avc1.640029', 'avc1.64002A', 'avc1.640033', 'hvc1.1.6.L153.B0', 'mp4a.40.2', 'mp4a.40.5', 'flac', 'opus'];

  const Source = window.ManagedMediaSource || window.MediaSource || null;
  const codecs = Source && typeof Source.isTypeSupported === 'function'
    ? MSE_CANDIDATES.filter(c => Source.isTypeSupported('video/mp4; codecs="' + c + '"'))
    : [];
  const mseVideo = codecs.some(c => /^(avc1|hvc1)/.test(c));
  const probe = document.createElement('video');
  const nativeHls = typeof probe.canPlayType === 'function' && probe.canPlayType('application/vnd.apple.mpegurl') !== '';
  /** Why this browser cannot use a mode, '' when it can: what it has, never what it says it is. */
  const unsupported = {
    webrtc: typeof window.RTCPeerConnection === 'function' ? '' : 'this browser has no WebRTC',
    mse: mseVideo ? '' : 'this browser has no Media Source Extensions for H.264 or H.265',
    hls: nativeHls || mseVideo ? '' : 'this browser plays no HLS and has no Media Source Extensions',
    mjpeg: '',
  };
  /**
   * HLS read over MSE where the browser has MSE (Chromium's own HLS does not
   * read fMP4 segments: measured in Edge), by the browser itself where it
   * has no MSE (an iPhone's Safari); `hls=native` or `hls=mse` asks for one.
   */
  const hlsAsked = OX.params.get('hls');
  const hlsEngine = hlsAsked === 'native' && nativeHls ? 'native'
    : hlsAsked === 'mse' && mseVideo ? 'mse'
      : window.MediaSource && mseVideo ? 'mse'
        : nativeHls ? 'native' : 'mse';

  /** Resolves on the first picture shown (or the first sound played, for a stream without one). */
  function picture(video, signal) {
    return new Promise((resolve, reject) => {
      let done = false;
      const events = ['playing', 'loadeddata', 'timeupdate', 'resize'];
      const finish = () => {
        if (done) return;
        done = true;
        events.forEach(e => video.removeEventListener(e, check));
        resolve();
      };
      const check = () => {
        if (video.readyState >= 2 && (video.videoWidth > 0 || (video.currentTime > 0.5 && !video.paused))) finish();
      };
      if (typeof video.requestVideoFrameCallback === 'function') video.requestVideoFrameCallback(() => finish());
      events.forEach(e => video.addEventListener(e, check));
      signal.addEventListener('abort', () => {
        if (done) return;
        done = true;
        reject(new Error('stopped'));
      });
      check();
    });
  }

  /** Resolves once ICE gathering ends, or after `ms`. */
  function gathered(pc, ms) {
    if (pc.iceGatheringState === 'complete') return Promise.resolve();
    return new Promise(resolve => {
      const timer = setTimeout(resolve, ms);
      pc.addEventListener('icegatheringstatechange', () => {
        if (pc.iceGatheringState === 'complete') { clearTimeout(timer); resolve(); }
      });
    });
  }

  /** One attempt to play one stream one way. */
  class Session {
    constructor(player, mode) {
      this.player = player;
      this.mode = mode;
      this.cleanups = [];
      this.abort = new AbortController();
      this.detail = '';
      let fail = null;
      this.failed = new Promise(resolve => { fail = resolve; });
      this.fail = error => fail(error instanceof Error ? error : new Error(String(error)));
    }

    later(task) { this.cleanups.push(task); }

    async start() {
      const player = this.player;
      const video = player.video;
      const picturesOnly = this.mode === 'mjpeg';
      video.hidden = picturesOnly;
      player.img.hidden = !picturesOnly;
      if (!picturesOnly) {
        const broken = () => this.fail(new Error('the browser stopped: ' + ((video.error && video.error.message) || 'a media error')));
        video.addEventListener('error', broken);
        this.later(() => video.removeEventListener('error', broken));
      }
      const begun = performance.now();
      let timer = null;
      const late = new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error('no picture in ' + FIRST_PICTURE_MS / 1000 + ' s')), FIRST_PICTURE_MS);
      });
      const failure = this.failed.then(error => { throw error; });
      try {
        await Promise.race([this[this.mode](), late, failure]);
      } finally {
        clearTimeout(timer);
      }
      this.firstPictureMs = Math.round(performance.now() - begun);
    }

    stop() {
      this.abort.abort();
      for (const task of this.cleanups.reverse()) {
        try { task(); } catch (error) { console.warn(error); }
      }
      this.cleanups = [];
    }

    async webrtc() {
      const { video, src } = this.player;
      const pc = new RTCPeerConnection({ bundlePolicy: 'max-bundle' });
      // The session's resource is deleted first, the connection closed once
      // the server has answered: closed first, the server ends the session
      // itself and the DELETE finds nothing.
      let resource = null;
      this.later(() => {
        if (!resource) { pc.close(); return; }
        const close = () => pc.close();
        fetch(resource, { method: 'DELETE', credentials: 'same-origin', keepalive: true }).then(close, close);
      });
      this.pc = pc;
      pc.addTransceiver('video', { direction: 'recvonly' });
      pc.addTransceiver('audio', { direction: 'recvonly' });
      const loose = new MediaStream();
      pc.addEventListener('track', ev => {
        const stream = ev.streams && ev.streams[0];
        if (stream) {
          if (video.srcObject !== stream) video.srcObject = stream;
        } else {
          loose.addTrack(ev.track);
          if (video.srcObject !== loose) video.srcObject = loose;
        }
      });
      this.later(() => { video.srcObject = null; });
      pc.addEventListener('connectionstatechange', () => {
        if (pc.connectionState === 'failed' || pc.connectionState === 'closed') this.fail(new Error('the connection ' + pc.connectionState));
      });
      await pc.setLocalDescription(await pc.createOffer());
      await gathered(pc, 1500);
      const response = await OX.api('api/webrtc?src=' + q(src), {
        method: 'POST',
        headers: { 'Content-Type': 'application/sdp' },
        body: pc.localDescription.sdp,
        signal: this.abort.signal,
      });
      const where = response.headers.get('Location');
      if (where) resource = new URL(where, location.href).href;
      await pc.setRemoteDescription({ type: 'answer', sdp: await response.text() });
      video.play().catch(() => {});
      await picture(video, this.abort.signal);
      const kinds = pc.getReceivers().filter(r => r.track && r.track.readyState === 'live').map(r => r.track.kind);
      this.detail = kinds.join(' and ');
    }

    async mse() {
      const { video, src } = this.player;
      if (!Source) throw new Error('no Media Source Extensions');
      const source = new Source();
      if (Source === window.ManagedMediaSource) video.disableRemotePlayback = true;
      const url = URL.createObjectURL(source);
      video.src = url;
      this.later(() => { video.removeAttribute('src'); video.load(); URL.revokeObjectURL(url); });
      await new Promise(resolve => source.addEventListener('sourceopen', resolve, { once: true }));
      const ws = new WebSocket(OX.wsUrl('api/ws?src=' + q(src)));
      ws.binaryType = 'arraybuffer';
      this.later(() => ws.close());
      let buffer = null;
      const queue = [];
      let queued = 0;
      const pump = () => {
        if (!buffer || buffer.updating || source.readyState !== 'open') return;
        const ranges = buffer.buffered;
        if (ranges.length) {
          const start = ranges.start(ranges.length - 1);
          const end = ranges.end(ranges.length - 1);
          if (video.currentTime < start || end - video.currentTime > 2.5) video.currentTime = Math.max(start, end - 0.3);
          if (video.currentTime - ranges.start(0) > 30) {
            buffer.remove(ranges.start(0), video.currentTime - 15);
            return;
          }
        }
        if (!queue.length) return;
        const data = queue.shift();
        queued -= data.byteLength;
        try {
          buffer.appendBuffer(data);
        } catch (error) {
          this.fail(error);
        }
      };
      ws.addEventListener('open', () => ws.send(JSON.stringify({ type: 'mse', value: codecs.join(',') })));
      ws.addEventListener('message', ev => {
        if (typeof ev.data === 'string') {
          let message = null;
          try { message = JSON.parse(ev.data); } catch (_) { return; }
          if (message.type === 'mse') {
            try {
              buffer = source.addSourceBuffer(message.value);
            } catch (_) {
              this.fail(new Error('this browser cannot play ' + message.value));
              return;
            }
            buffer.addEventListener('updateend', pump);
            this.detail = String(message.value).replace(/^video\/mp4;\s*/, '');
            pump();
          } else if (message.type === 'error') {
            this.fail(new Error(message.value));
          }
          return;
        }
        queue.push(ev.data);
        queued += ev.data.byteLength;
        if (queued > MSE_BACKLOG) this.fail(new Error('the browser fell ' + OX.bytes(MSE_BACKLOG) + ' behind'));
        else pump();
      });
      ws.addEventListener('close', ev => this.fail(new Error('the WebSocket closed' + (ev.reason ? ': ' + ev.reason : ''))));
      video.play().catch(() => {});
      await picture(video, this.abort.signal);
    }

    async hls() {
      const { video, src } = this.player;
      if (hlsEngine === 'native') {
        // MPEG-TS, the form every native player reads (go2rtc's default).
        video.src = 'api/stream.m3u8?src=' + q(src);
        this.later(() => { video.removeAttribute('src'); video.load(); });
        video.play().catch(() => {});
        await picture(video, this.abort.signal);
        this.detail = "the browser's own HLS";
        return;
      }
      const reader = new window.OXHls.Reader(video, 'api/stream.m3u8?src=' + q(src) + '&mp4', error => this.fail(error));
      this.later(() => reader.stop());
      await reader.start();
      await picture(video, this.abort.signal);
      this.detail = 'fMP4 segments read over MSE' + (reader.codecs ? ', ' + reader.codecs : '');
    }

    async mjpeg() {
      const { img, src } = this.player;
      this.later(() => img.removeAttribute('src'));
      await new Promise((resolve, reject) => {
        const poll = setInterval(() => { if (img.naturalWidth > 0) finish(); }, 100);
        const clear = () => {
          clearInterval(poll);
          img.removeEventListener('load', finish);
          img.removeEventListener('error', failed);
        };
        function finish() { clear(); resolve(); }
        function failed() { clear(); reject(new Error('the picture stream failed')); }
        img.addEventListener('load', finish);
        img.addEventListener('error', failed);
        this.abort.signal.addEventListener('abort', () => { clear(); reject(new Error('stopped')); });
        img.src = 'api/stream.mjpeg?src=' + q(src);
      });
      const lost = () => this.fail(new Error('the picture stream ended'));
      img.addEventListener('error', lost);
      this.later(() => img.removeEventListener('error', lost));
      this.detail = img.naturalWidth + ' × ' + img.naturalHeight;
    }
  }

  /** One stream on the page. */
  class Player {
    constructor(src, modes, forced) {
      this.src = src;
      this.modes = modes;
      this.forced = forced;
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
      this.figure = el('figure', { class: 'player', data: { src, state: 'starting' } },
        el('div', { class: 'screen' }, this.video, this.img, this.overlay),
        el('figcaption', {},
          el('div', { class: 'head' }, el('h2', { text: src }), this.select),
          this.status,
          this.notes,
          el('div', { class: 'controls' },
            this.power, this.sound, fullscreen,
            el('a', { class: 'button small', href: 'api/frame.jpeg?src=' + q(src), target: '_blank', rel: 'noopener' }, 'Snapshot'),
            el('a', { class: 'button small', href: 'links.html?src=' + q(src) }, 'Links'))));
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

    async run() {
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

  /** go2rtc's `mode`: one mode, or several in order (comma separated or repeated). */
  function modesOf(values) {
    const asked = values.flatMap(v => v.split(',')).map(v => v.trim().toLowerCase()).filter(v => MODES.includes(v));
    return [...new Set(asked)];
  }

  const players = [];
  window.OXPlayers = players;

  function start() {
    const box = document.getElementById('players');
    const sources = OX.params.getAll('src').filter(Boolean);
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
    const asked = modesOf(OX.params.getAll('mode'));
    const forced = asked.length === 1 ? asked[0] : null;
    const modes = asked.length > 1 ? asked : MODES;
    document.title = sources.join(', ') + ' - oxrtc';
    document.getElementById('title').textContent = sources.length === 1 ? sources[0] : sources.length + ' streams';
    box.classList.toggle('single', sources.length === 1);
    for (const src of sources) {
      const player = new Player(src, modes, forced);
      players.push(player);
      box.append(player.figure);
      player.run();
    }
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

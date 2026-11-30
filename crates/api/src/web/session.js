// One attempt to play one stream one way - WebRTC (WHEP), MSE (/api/ws),
// HLS (this server's fMP4 over MSE, or the browser's own), MJPEG - and what
// this browser can play, detected from what it has, never from its
// User-Agent. The player (player.js) tries them in turn.
'use strict';

(function () {
  const { q } = OX;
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
      let answer = await response.text();
      if (this.player.tcp) {
        answer = answer.split(/\r?\n/).filter(line => !(line.startsWith('a=candidate') && / udp /i.test(line))).join('\r\n');
      }
      await pc.setRemoteDescription({ type: 'answer', sdp: answer });
      video.play().catch(() => {});
      await picture(video, this.abort.signal);
      const kinds = pc.getReceivers().filter(r => r.track && r.track.readyState === 'live').map(r => r.track.kind);
      this.detail = kinds.join(' and ') + (this.player.tcp ? ' over TCP' : '');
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

  window.OXSession = { Session, MODES, NAMES, unsupported, codecs, hlsEngine };
})();

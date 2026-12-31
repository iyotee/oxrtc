// The player's Talk control: the browser's microphone to the camera's speaker.
// Over its own peer connection, on /api/ws?src=<stream> with one sending audio
// line: the picture never restarts for it, it works whatever way the stream is
// being watched (WebRTC, MSE, HLS, MJPEG), and the camera's speaker is only
// asked for when somebody talks. The server says what became of the
// microphone in `talk` messages; nothing is sent before a click or a key.
'use strict';

(function () {
  const { el, fill, q } = OX;
  const Parts = window.OXTalkParts;

  /** Every player's control, and the one Space talks through. */
  const controls = [];
  let current = null;

  class Talk {
    constructor(src) {
      this.src = src;
      this.on = false;
      this.attempt = 0;
      this.press = null;
      this.space = false;
      this.pc = null;
      this.ws = null;
      this.sender = null;
      this.stream = null;
      this.meterFrame = 0;
      this.audio = null;
      this.build();
    }

    build() {
      this.button = el('button', {
        type: 'button', class: 'small talk', 'aria-pressed': 'false',
        title: 'Talk to the camera: hold the button (or Space), or click to leave the microphone open',
        onpointerdown: event => this.pointerDown(event),
        onpointerup: () => this.release(),
        onpointercancel: () => this.release(),
        oncontextmenu: event => event.preventDefault(),
        // A pointer is handled above; this is Enter on the focused button.
        onclick: event => { if (event.detail === 0) this.toggle(); },
      }, 'Talk');
      this.device = el('select', { 'aria-label': 'Microphone', hidden: true, onchange: () => this.changeDevice() });
      this.meter = el('meter', { min: 0, max: 1, value: 0, 'aria-label': 'Microphone level', hidden: true });
      this.line = el('span', { class: 'talk-line', role: 'status', 'aria-live': 'polite' });
      this.row = el('div', { class: 'talk-row', hidden: true, data: { talk: 'off' } }, this.device, this.meter, this.line);
    }

    say(kind, text, state) {
      this.row.hidden = false;
      this.row.dataset.talk = state || kind;
      this.line.dataset.kind = kind;
      fill(this.line, text);
    }

    pointerDown(event) {
      if (event.button !== 0) return;
      try { this.button.setPointerCapture(event.pointerId); } catch (_) { /* a synthetic pointer */ }
      this.pressNow();
    }

    /** A press of the button or of Space. */
    pressNow() {
      current = this;
      if (Parts.pressed(this.on) === 'stop') {
        this.press = null;
        this.stop();
      } else {
        this.press = { at: performance.now(), started: true };
        this.start();
      }
    }

    release() {
      const press = this.press;
      this.press = null;
      if (Parts.released(press, performance.now()) === 'stop') this.stop();
    }

    /** Space was released: what it opened is closed. */
    letGo() {
      if (!this.space) return;
      this.space = false;
      this.stop();
    }

    toggle() {
      current = this;
      this.press = null;
      if (Parts.pressed(this.on) === 'stop') this.stop();
      else this.start();
    }

    /** Why this page cannot open a microphone, empty when it can. */
    blocked(allow) {
      if (allow && allow.talk === false) return 'Two-way audio is turned off on this server (api.allow_talk).';
      const media = navigator.mediaDevices;
      return window.OXWhip.secureNotice({
        isSecureContext: window.isSecureContext,
        protocol: location.protocol,
        host: location.host,
        userMedia: !!media && typeof media.getUserMedia === 'function',
        peerConnection: typeof window.RTCPeerConnection === 'function',
      }, { user: true });
    }

    async start() {
      const attempt = ++this.attempt;
      this.close();
      this.on = true;
      this.button.setAttribute('aria-pressed', 'true');
      this.say('info', 'Asking for the microphone...', 'asking');
      // Made inside the click or the key press, which is what lets it run.
      try { this.audio = new AudioContext(); } catch (_) { this.audio = null; }
      const info = await OX.ready;
      if (attempt !== this.attempt) return;
      const why = this.blocked(info.allow);
      if (why) return this.stop('bad', why, 'blocked');
      let stream;
      try {
        stream = await navigator.mediaDevices.getUserMedia(Parts.constraints(this.device.value));
      } catch (error) {
        if (attempt === this.attempt) this.stop('bad', window.OXMagic.captureError(error, 'microphone'), 'refused');
        return;
      }
      if (attempt !== this.attempt) {
        stream.getTracks().forEach(track => track.stop());
        return;
      }
      this.stream = stream;
      this.watch(stream);
      this.listDevices(stream);
      this.say('info', 'Connecting the microphone...', 'connecting');
      this.connect(attempt, stream.getAudioTracks()[0]);
    }

    connect(attempt, track) {
      const pc = new RTCPeerConnection({ iceServers: [], bundlePolicy: 'max-bundle' });
      this.pc = pc;
      this.sender = pc.addTransceiver(track, { direction: 'sendonly' }).sender;
      track.addEventListener('ended', () => {
        if (attempt === this.attempt && this.sender && this.sender.track === track) this.stop('bad', 'The microphone stopped: the device was taken or unplugged.', 'ended');
      });
      const ws = new WebSocket(window.OXMagic.socketUrl(location.href, '?src=' + q(this.src)));
      this.ws = ws;
      const queued = [];
      let offered = false;
      const send = message => { if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify(message)); };
      pc.onicecandidate = event => {
        if (!event.candidate) return;
        const message = { type: 'webrtc/candidate', value: event.candidate.candidate };
        if (offered) send(message); else queued.push(message);
      };
      pc.onconnectionstatechange = () => {
        if (attempt === this.attempt && pc.connectionState === 'failed') {
          this.stop('bad', 'The connection failed: the server could not be reached over UDP from this browser.', 'failed');
        }
      };
      ws.onopen = async () => {
        try {
          await pc.setLocalDescription(await pc.createOffer());
          send({ type: 'webrtc/offer', value: pc.localDescription.sdp });
          offered = true;
          queued.splice(0).forEach(send);
        } catch (error) {
          if (attempt === this.attempt) this.stop('bad', 'The offer could not be made: ' + error.message, 'failed');
        }
      };
      ws.onmessage = async event => {
        let message;
        try { message = JSON.parse(event.data); } catch (_) { return; }
        if (attempt !== this.attempt || !message) return;
        if (message.type === 'webrtc/candidate') {
          if (message.value) pc.addIceCandidate({ candidate: message.value, sdpMid: '0' }).catch(() => { /* a late or foreign candidate */ });
        } else if (message.type === 'webrtc/answer') {
          try {
            await pc.setRemoteDescription({ type: 'answer', sdp: message.value });
          } catch (error) {
            if (attempt === this.attempt) this.stop('bad', 'The answer was refused: ' + error.message, 'failed');
          }
        } else if (message.type === 'talk') {
          const line = Parts.stateLine(message.value);
          if (!line) return;
          if (line.over) this.stop(line.kind, line.text, message.value.state);
          else this.say(line.kind, line.text, message.value.state);
        } else if (message.type === 'error') {
          const line = Parts.errorLine(message.value);
          this.stop(line.kind, line.text, 'unavailable');
        }
      };
      ws.onclose = () => {
        if (attempt === this.attempt) this.stop('bad', 'The server closed the connection.', 'failed');
      };
    }

    /** The level the meter shows, while the microphone is open. */
    watch(stream) {
      cancelAnimationFrame(this.meterFrame);
      if (!this.audio) return;
      if (this.source) this.source.disconnect();
      this.source = this.audio.createMediaStreamSource(stream);
      const analyser = this.audio.createAnalyser();
      analyser.fftSize = 1024;
      this.source.connect(analyser);
      const samples = new Float32Array(analyser.fftSize);
      this.meter.hidden = false;
      const tick = () => {
        analyser.getFloatTimeDomainData(samples);
        this.meter.value = Parts.level(samples);
        this.meterFrame = requestAnimationFrame(tick);
      };
      this.audio.resume().catch(() => {});
      tick();
    }

    /** The microphones, once the permission gave them their names. */
    async listDevices(stream) {
      let devices = [];
      try { devices = Parts.microphones(await navigator.mediaDevices.enumerateDevices()); } catch (_) { return; }
      if (this.stream !== stream) return;
      const track = stream.getAudioTracks()[0];
      const used = track && track.getSettings ? track.getSettings().deviceId : '';
      fill(this.device, devices.map(d => el('option', { value: d.id }, d.name)));
      if (used) this.device.value = used;
      this.device.hidden = devices.length < 2;
    }

    /** Another microphone, on the same connection: nothing is renegotiated. */
    async changeDevice() {
      if (!this.on || !this.sender) return;
      const attempt = this.attempt;
      try {
        const stream = await navigator.mediaDevices.getUserMedia(Parts.constraints(this.device.value));
        if (attempt !== this.attempt) { stream.getTracks().forEach(t => t.stop()); return; }
        const old = this.stream;
        this.stream = stream;
        const track = stream.getAudioTracks()[0];
        await this.sender.replaceTrack(track);
        if (old) old.getTracks().forEach(t => t.stop());
        this.watch(stream);
      } catch (error) {
        if (attempt === this.attempt) this.say('warn', window.OXMagic.captureError(error, 'microphone'));
      }
    }

    /** Closes the connection and lets the microphone go. */
    close() {
      if (this.ws) {
        this.ws.onopen = this.ws.onmessage = this.ws.onclose = null;
        try { this.ws.close(); } catch (_) { /* already closed */ }
        this.ws = null;
      }
      if (this.pc) {
        this.pc.onicecandidate = this.pc.onconnectionstatechange = null;
        try { this.pc.close(); } catch (_) { /* already closed */ }
        this.pc = null;
      }
      this.sender = null;
      if (this.stream) { this.stream.getTracks().forEach(t => t.stop()); this.stream = null; }
      cancelAnimationFrame(this.meterFrame);
      if (this.source) { this.source.disconnect(); this.source = null; }
      if (this.audio) { this.audio.close().catch(() => {}); this.audio = null; }
      this.meter.value = 0;
      this.meter.hidden = true;
    }

    /** Ends the talk; `text` says why when the person did not stop it. */
    stop(kind, text, state) {
      if (!this.on && !text) return;
      this.attempt++;
      this.on = false;
      this.press = null;
      this.close();
      this.button.setAttribute('aria-pressed', 'false');
      this.say(kind || 'info', text || 'Microphone off.', state || 'off');
    }
  }

  /** A control for the player of `src`. */
  function attach(src) {
    const talk = new Talk(src);
    controls.push(talk);
    return talk;
  }

  function spaceControl(event) {
    if (event.code !== 'Space' || event.ctrlKey || event.metaKey || event.altKey) return null;
    const talk = current || (controls.length === 1 ? controls[0] : null);
    if (!talk || !talk.button.isConnected || talk.button.closest('[hidden]')) return null;
    return Parts.spaceTalks(event.target === document.body ? null : event.target, talk.button) ? talk : null;
  }

  document.addEventListener('keydown', event => {
    const talk = spaceControl(event);
    if (!talk) return;
    event.preventDefault();
    // Space is push-to-talk only: a tap by accident must never leave the
    // microphone open. A microphone the button left open is not touched.
    if (!event.repeat && !talk.on) {
      talk.space = true;
      current = talk;
      talk.start();
    }
  });
  document.addEventListener('keyup', event => {
    const talk = spaceControl(event);
    if (!talk) return;
    event.preventDefault();
    talk.letGo();
  });
  // A key released in another window is never heard here.
  addEventListener('blur', () => controls.forEach(talk => talk.letGo()));
  addEventListener('pagehide', () => controls.forEach(talk => talk.stop()));

  window.OXTalk = { attach };
})();

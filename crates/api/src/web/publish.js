// The publish page: turns this browser into a camera for one stream of this
// server. It picks the sources (camera, microphone, screen, the screen's sound
// mixed with the microphone), builds the stream and hands it to
// `OXWhip.WhipPublisher` (whip.js), which speaks WHIP to this server's own
// address only - the page has no way to publish anywhere else.
'use strict';

(function () {
  const { el, fill } = OX;
  const ENDPOINT = 'api/webrtc?dst=';
  const params = OX.params;

  const nodes = {};
  for (const id of ['secure', 'controls', 'dst', 'stream-names', 'video-source', 'camera', 'camera-field', 'audio-source',
    'microphone', 'microphone-field', 'labels-hint', 'width', 'height', 'fps', 'facing', 'video-codec', 'audio-codec',
    'video-kbps', 'audio-kbps', 'echo', 'noise', 'gain', 'start', 'stop', 'preview', 'state', 'message', 'hint', 'numbers']) {
    nodes[id] = document.getElementById(id);
  }

  let publisher = null;
  let captured = null;
  let statsTimer = null;
  let begun = 0;

  /** The page, plainly, for what this browser cannot do at all. */
  function secureNotice() {
    const host = location.host;
    if (!window.isSecureContext) {
      return 'The browser allows a camera, a microphone or a screen only on a secure page: https, or localhost. This page is served over '
        + location.protocol.replace(':', '') + ' from ' + host + '. Open it on this machine as localhost:<port> in the address bar, or put a TLS reverse proxy in front of oxrtc (see SECURITY.md).';
    }
    if (!navigator.mediaDevices || typeof navigator.mediaDevices.getUserMedia !== 'function') {
      return 'This browser has no camera or microphone interface (getUserMedia).';
    }
    if (typeof window.RTCPeerConnection !== 'function') return 'This browser has no WebRTC.';
    return '';
  }

  const kindName = { videoinput: 'Camera', audioinput: 'Microphone' };

  /** Fills a device list, keeping the choice; the names appear once the browser has allowed a device. */
  function listDevices(select, devices, kind) {
    const kept = select.value;
    const options = devices.filter(d => d.kind === kind).map((device, index) =>
      el('option', { value: device.deviceId, text: device.label || kindName[kind] + ' ' + (index + 1) }));
    fill(select, options.length ? options : el('option', { value: '', text: 'none found' }));
    if (kept && options.some(o => o.value === kept)) select.value = kept;
    return devices.some(d => d.kind === kind && !d.label);
  }

  async function refreshDevices() {
    if (!navigator.mediaDevices || typeof navigator.mediaDevices.enumerateDevices !== 'function') return;
    let devices = [];
    try { devices = await navigator.mediaDevices.enumerateDevices(); } catch (_) { return; }
    const unnamed = listDevices(nodes.camera, devices, 'videoinput') | listDevices(nodes.microphone, devices, 'audioinput');
    nodes['labels-hint'].hidden = !unnamed;
  }

  /** Lists the codecs this browser can send, in the order it would offer them. */
  function listCodecs() {
    for (const [kind, select] of [['video', nodes['video-codec']], ['audio', nodes['audio-codec']]]) {
      for (const choice of OXWhip.codecChoices(kind)) select.append(el('option', { value: choice.mime, text: choice.label }));
    }
  }

  /** What shows or hides with the sources chosen. */
  function applySources() {
    const video = nodes['video-source'].value;
    const audio = nodes['audio-source'].value;
    nodes['camera-field'].hidden = video !== 'camera';
    nodes['microphone-field'].hidden = audio !== 'microphone' && audio !== 'both';
    const screen = video === 'screen';
    for (const option of nodes['audio-source'].options) {
      if (option.value === 'screen' || option.value === 'both') option.disabled = !screen;
    }
    if (!screen && (audio === 'screen' || audio === 'both')) nodes['audio-source'].value = 'microphone';
    const hasDisplay = navigator.mediaDevices && typeof navigator.mediaDevices.getDisplayMedia === 'function';
    nodes['video-source'].querySelector('[value="screen"]').disabled = !hasDisplay;
  }

  const num = node => {
    const value = Number(node.value);
    return Number.isFinite(value) && value > 0 ? value : 0;
  };

  function videoConstraints() {
    const out = {};
    if (num(nodes.width)) out.width = { ideal: num(nodes.width) };
    if (num(nodes.height)) out.height = { ideal: num(nodes.height) };
    if (num(nodes.fps)) out.frameRate = { ideal: num(nodes.fps) };
    return out;
  }

  function audioConstraints() {
    return {
      echoCancellation: nodes.echo.checked,
      noiseSuppression: nodes.noise.checked,
      autoGainControl: nodes.gain.checked,
    };
  }

  /** What went wrong asking for a device or a screen, in plain words. */
  function captureError(error) {
    const name = error && error.name;
    if (name === 'NotAllowedError') {
      return 'The browser (or the operating system) did not let this page use the camera, microphone or screen. Allow it in the site settings next to the address, then press Start again.';
    }
    if (name === 'NotFoundError') return 'No camera or microphone was found. Plug one in, or choose another source.';
    if (name === 'NotReadableError') return 'The device is in use by another program, or the system refused it. Close the other program and try again.';
    if (name === 'OverconstrainedError') return 'This device cannot do what the settings ask' + (error.constraint ? ' (' + error.constraint + ')' : '') + '. Clear the width, height and frame rate and try again.';
    if (name === 'AbortError') return 'The browser stopped the request before it finished.';
    if (name === 'SecurityError') return 'The browser refused the request for security reasons: ' + (error.message || '') ;
    return (error && error.message) || String(error);
  }

  /** The stream to publish, from the sources chosen; throws what `captureError` reads. */
  async function capture() {
    const videoKind = nodes['video-source'].value;
    const audioKind = nodes['audio-source'].value;
    const devices = navigator.mediaDevices;
    const stream = new MediaStream();
    const owned = [];
    const want = { video: false, audio: false };
    if (videoKind === 'camera') {
      const constraints = videoConstraints();
      // A facing mode (a phone's front or back camera) takes the place of a chosen device.
      if (nodes.facing.value) constraints.facingMode = { ideal: nodes.facing.value };
      else if (nodes.camera.value) constraints.deviceId = { exact: nodes.camera.value };
      want.video = constraints;
    }
    const wantsMic = audioKind === 'microphone' || audioKind === 'both';
    if (wantsMic) {
      want.audio = audioConstraints();
      if (nodes.microphone.value) want.audio.deviceId = { exact: nodes.microphone.value };
    }
    let mic = null;
    if (want.video || want.audio) {
      const got = await devices.getUserMedia({ video: want.video, audio: want.audio });
      owned.push(...got.getTracks());
      if (want.video) got.getVideoTracks().forEach(t => stream.addTrack(t));
      if (wantsMic) mic = got.getAudioTracks()[0] || null;
    }
    let screen = null;
    if (videoKind === 'screen') {
      screen = await devices.getDisplayMedia({
        video: videoConstraints(), audio: audioKind === 'screen' || audioKind === 'both',
      });
      owned.push(...screen.getTracks());
      screen.getVideoTracks().forEach(t => stream.addTrack(t));
    }
    const screenSound = screen ? screen.getAudioTracks()[0] || null : null;
    if ((audioKind === 'screen' || audioKind === 'both') && !screenSound) {
      owned.forEach(t => t.stop());
      throw new Error('The browser shared no sound with the screen. Choose a tab or the whole screen and tick the box that shares its sound; Firefox and Safari cannot share it.');
    }
    let context = null;
    if (audioKind === 'screen') stream.addTrack(screenSound);
    else if (audioKind === 'microphone' && mic) stream.addTrack(mic);
    else if (audioKind === 'both' && mic && screenSound) {
      // Two sounds become one: the stream carries a single audio track.
      context = new AudioContext();
      const out = context.createMediaStreamDestination();
      context.createMediaStreamSource(new MediaStream([mic])).connect(out);
      context.createMediaStreamSource(new MediaStream([screenSound])).connect(out);
      if (context.state === 'suspended') await context.resume();
      const mixed = out.stream.getAudioTracks()[0];
      owned.push(mixed);
      stream.addTrack(mixed);
    }
    if (!stream.getTracks().length) {
      throw new Error('There is nothing to publish: choose a picture or a sound source.');
    }
    return { stream, owned, context };
  }

  function release() {
    if (!captured) return;
    captured.owned.forEach(track => track.stop());
    if (captured.context) captured.context.close().catch(() => {});
    captured = null;
    nodes.preview.srcObject = null;
  }

  function show(state, message) {
    nodes.state.textContent = state;
    nodes.state.className = 'badge state-' + (state === 'stopped' ? 'idle' : state);
    nodes.message.textContent = message || '';
    const live = state === 'connecting' || state === 'publishing' || state === 'retrying';
    nodes.start.disabled = live;
    nodes.stop.disabled = !live;
    for (const id of ['dst', 'video-source', 'camera', 'audio-source', 'microphone', 'width', 'height', 'fps', 'facing',
      'video-codec', 'audio-codec', 'video-kbps', 'audio-kbps', 'echo', 'noise', 'gain']) {
      nodes[id].disabled = live;
    }
    if (!live) applySources();
  }

  function showHint(text) {
    nodes.hint.textContent = text || '';
    nodes.hint.hidden = !text;
  }

  const row = (name, value) => [el('dt', { text: name }), el('dd', { text: value })];

  /** The numbers, once a second. */
  async function tick() {
    if (!publisher) return;
    const out = await publisher.stats().catch(() => null);
    if (!out) return;
    const video = out.video;
    const audio = out.audio;
    const kbps = value => (value === null || value === undefined ? '-' : value + ' kbit/s');
    fill(nodes.numbers,
      row('Picture', video ? [video.codec || '-', video.width ? video.width + 'x' + video.height : '', video.fps ? Math.round(video.fps) + ' fps' : ''].filter(Boolean).join(', ') : 'none'),
      row('Picture rate', video ? kbps(video.kbps) : '-'),
      row('Sound', audio ? (audio.codec || '-') + ', ' + kbps(audio.kbps) : 'none'),
      row('Packets lost', String((video ? video.lost : 0) + (audio ? audio.lost : 0))),
      row('Round trip', out.rttMs === null ? '-' : out.rttMs + ' ms'),
      row('Publishing for', OX.duration((performance.now() - begun) / 1000)));
  }

  async function start(event) {
    event.preventDefault();
    if (publisher) return;
    const name = nodes.dst.value.trim();
    if (!name) { nodes.dst.focus(); show('failed', 'Give the stream a name.'); return; }
    showHint('');
    show('connecting', 'Asking for the sources...');
    try {
      captured = await capture();
    } catch (error) {
      show('failed', captureError(error));
      return;
    }
    refreshDevices();
    nodes.preview.srcObject = captured.stream;
    nodes.preview.play().catch(() => {});
    for (const track of captured.stream.getTracks()) {
      track.addEventListener('ended', () => { if (publisher) stop('A source ended: the camera was unplugged or the screen stopped being shared.'); });
    }
    begun = performance.now();
    const options = {
      video: { codec: nodes['video-codec'].value || null, maxBitrate: num(nodes['video-kbps']) * 1000 },
      audio: { codec: nodes['audio-codec'].value || null, maxBitrate: num(nodes['audio-kbps']) * 1000 },
      onstate: (state, detail) => { if (publisher) show(state, detail); },
      onerror: error => {
        if (error.status === 401) OX.toLogin();
        showHint(error.hint);
      },
    };
    publisher = new OXWhip.WhipPublisher(ENDPOINT + OX.q(name), options);
    history.replaceState(null, '', '?dst=' + OX.q(name) + (params.get('compact') ? '&compact=1' : ''));
    try {
      await publisher.start(captured.stream);
      clearInterval(statsTimer);
      statsTimer = setInterval(tick, 1000);
    } catch (error) {
      if (publisher) { publisher = null; release(); }
      if (error.message !== 'Stopped.') show('failed', error.message);
    }
  }

  async function stop(message) {
    const current = publisher;
    publisher = null;
    clearInterval(statsTimer);
    fill(nodes.numbers);
    if (current) await current.stop();
    release();
    show('stopped', message || 'Stopped.');
  }

  function init() {
    if (params.get('compact')) document.body.classList.add('compact');
    nodes.dst.value = params.get('dst') || '';
    const notice = secureNotice();
    nodes.secure.hidden = !notice;
    nodes.secure.textContent = notice;
    listCodecs();
    applySources();
    nodes['video-source'].addEventListener('change', applySources);
    nodes['audio-source'].addEventListener('change', applySources);
    nodes.controls.addEventListener('submit', start);
    nodes.stop.addEventListener('click', () => stop());
    if (navigator.mediaDevices && navigator.mediaDevices.addEventListener) {
      navigator.mediaDevices.addEventListener('devicechange', refreshDevices);
    }
    // The session is ended on the server when the page goes (fetch with keepalive).
    window.addEventListener('pagehide', () => { if (publisher) publisher.stopNow(); });
    refreshDevices();
    OX.json('api/streams').then(streams => {
      fill(nodes['stream-names'], Object.keys(streams || {}).sort().map(name => el('option', { value: name })));
    }, () => {});
    show('idle', notice ? 'Not available here.' : 'Ready.');
    if (notice) nodes.start.disabled = true;
  }

  OX.ready.then(init);
})();

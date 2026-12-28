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
    'video-kbps', 'audio-kbps', 'echo', 'noise', 'gain', 'start', 'stop', 'mute-video', 'mute-audio', 'preview', 'state', 'message',
    'hint', 'numbers', 'selftest-run', 'selftest-copy', 'selftest-out']) {
    nodes[id] = document.getElementById(id);
  }

  let publisher = null;
  let captured = null;
  let statsTimer = null;
  let begun = 0;
  let wake = null;
  let silent = 0;
  let warned = false;
  let switching = Promise.resolve();
  const muted = { video: false, audio: false };
  const lost = new Set();
  /** The sources as the page last applied them, to put a choice back when switching fails. */
  const applied = {};
  const SWITCHES = { 'video-source': 'video', camera: 'video', facing: 'video', microphone: 'audio' };

  /** The page, plainly, for what this browser cannot do at all. */
  function secureNotice() {
    const media = navigator.mediaDevices;
    return OXWhip.secureNotice({
      isSecureContext: window.isSecureContext,
      protocol: location.protocol,
      host: location.host,
      userMedia: !!media && typeof media.getUserMedia === 'function',
      displayMedia: !!media && typeof media.getDisplayMedia === 'function',
      peerConnection: typeof window.RTCPeerConnection === 'function',
    }, { user: true, display: false });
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

  /** The stream to publish, from the sources chosen (see publish_capture.js); `only` is 'video' or 'audio' to switch one. */
  const capture = only => OXCapture.capture(nodes, only);
  const captureError = OXCapture.captureError;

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
    for (const id of ['dst', 'audio-source', 'width', 'height', 'fps', 'video-codec', 'audio-codec', 'video-kbps', 'audio-kbps',
      'echo', 'noise', 'gain']) {
      nodes[id].disabled = live;
    }
    // A source can be switched while publishing: the track is replaced and no new offer is made.
    const soundOfScreen = nodes['audio-source'].value === 'screen' || nodes['audio-source'].value === 'both';
    nodes['video-source'].disabled = live && soundOfScreen;
    nodes.camera.disabled = false;
    nodes.facing.disabled = false;
    nodes.microphone.disabled = live && nodes['audio-source'].value !== 'microphone';
    for (const kind of ['video', 'audio']) {
      nodes['mute-' + kind].disabled = !live || !(captured && captured.stream.getTracks().some(t => t.kind === kind));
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
    // A codec listed and no bytes sent (Firefox without its OpenH264 plugin): said once, after five seconds.
    silent = video && video.kbps === 0 ? silent + 1 : 0;
    if (silent >= 5 && !warned) {
      warned = true;
      showHint('This browser reports a picture but is not sending one. A browser with no encoder for the codec does that (Firefox without its OpenH264 plugin, for H.264): choose VP8 or VP9 under Settings, if the server takes them.');
    }
    const kbps = value => (value === null || value === undefined ? '-' : value + ' kbit/s');
    fill(nodes.numbers,
      row('Picture', video ? [video.codec || '-', video.width ? video.width + 'x' + video.height : '', video.fps ? Math.round(video.fps) + ' fps' : ''].filter(Boolean).join(', ') : 'none'),
      row('Picture rate', video ? kbps(video.kbps) : '-'),
      row('Sound', audio ? (audio.codec || '-') + ', ' + kbps(audio.kbps) : 'none'),
      row('Packets lost', String((video ? video.lost : 0) + (audio ? audio.lost : 0))),
      row('Round trip', out.rttMs === null ? '-' : out.rttMs + ' ms'),
      row('Publishing for', OX.duration((performance.now() - begun) / 1000)));
  }

  function paintMute() {
    for (const kind of ['video', 'audio']) {
      nodes['mute-' + kind].setAttribute('aria-pressed', String(muted[kind]));
      nodes['mute-' + kind].textContent = (muted[kind] ? 'Unmute ' : 'Mute ') + (kind === 'video' ? 'picture' : 'sound');
    }
  }

  /** A muted track sends black frames or silence: the stream never stalls. */
  function toggleMute(kind) {
    muted[kind] = !muted[kind];
    if (captured) captured.stream.getTracks().filter(t => t.kind === kind).forEach(t => { t.enabled = !muted[kind]; });
    paintMute();
  }

  async function keepAwake() {
    if (!publisher || wake || !('wakeLock' in navigator)) return;
    try {
      wake = await navigator.wakeLock.request('screen');
      document.body.dataset.wake = 'on';
      wake.addEventListener('release', () => { wake = null; document.body.dataset.wake = 'off'; });
    } catch (_) { wake = null; document.body.dataset.wake = 'off'; }
  }

  function letSleep() {
    if (wake) wake.release().catch(() => {});
    wake = null;
    document.body.dataset.wake = 'off';
  }

  /** A source that ends stops the session, unless the page is hidden: a phone pauses capture then and the page takes it again on return. */
  function watch(track) {
    track.addEventListener('ended', () => {
      if (!publisher || !captured || !captured.stream.getTracks().includes(track)) return;
      if (document.hidden) lost.add(track.kind);
      else stop('A source ended: the camera was unplugged or the screen stopped being shared.');
    });
  }

  function remember() {
    for (const id of Object.keys(SWITCHES)) applied[id] = nodes[id].value;
  }

  /** Captures the new source of `kind` and sends it in the place of the old one; false, with the reason shown, when it could not. */
  async function switchSource(kind) {
    if (!publisher || !captured) return false;
    const current = captured;
    let next = null;
    try {
      next = await capture(kind);
      const track = next.stream.getTracks()[0];
      await publisher.replaceTrack(track);
      for (const old of current.stream.getTracks().filter(t => t.kind === kind)) {
        current.stream.removeTrack(old);
        current.owned = current.owned.filter(t => t !== old);
        old.stop();
      }
      current.stream.addTrack(track);
      current.owned.push(...next.owned);
      track.enabled = !muted[kind];
      watch(track);
      lost.delete(kind);
      remember();
      showHint('');
      refreshDevices();
      return true;
    } catch (error) {
      if (next) next.owned.forEach(t => t.stop());
      for (const [id, k] of Object.entries(SWITCHES)) if (k === kind && applied[id] !== undefined) nodes[id].value = applied[id];
      showHint(captureError(error));
      return false;
    }
  }

  /** The page is back in front: the screen is kept awake again, a pause is cut short, a capture a phone paused is taken again. */
  async function comeBack() {
    if (document.hidden || !publisher) return;
    keepAwake();
    publisher.nudge();
    for (const track of captured ? captured.stream.getTracks() : []) {
      if (track.readyState === 'ended') lost.add(track.kind);
    }
    for (const kind of [...lost]) {
      if (!(await switchSource(kind))) { stop('A source ended while the page was hidden, and could not be taken again: press Start.'); return; }
    }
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
    captured.stream.getTracks().forEach(watch);
    silent = 0;
    warned = false;
    lost.clear();
    remember();
    paintMute();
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
    history.replaceState(null, '', location.pathname + '?dst=' + OX.q(name) + (params.get('compact') ? '&compact=1' : ''));
    try {
      await publisher.start(captured.stream);
      clearInterval(statsTimer);
      statsTimer = setInterval(tick, 1000);
      keepAwake();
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
    letSleep();
    muted.video = muted.audio = false;
    paintMute();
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
    nodes['mute-video'].addEventListener('click', () => toggleMute('video'));
    nodes['mute-audio'].addEventListener('click', () => toggleMute('audio'));
    for (const id of Object.keys(SWITCHES)) {
      nodes[id].addEventListener('change', () => { if (publisher) switching = switching.then(() => switchSource(SWITCHES[id])); });
    }
    document.addEventListener('visibilitychange', comeBack);
    OXSelfTest.wire(nodes, () => ({ state: nodes.state.textContent, numbers: nodes.numbers.innerText, message: nodes.message.textContent }));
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

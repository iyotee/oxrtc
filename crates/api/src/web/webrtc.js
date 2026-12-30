// webrtc.html: go2rtc's "WebRTC Magic" page under its own name, written for
// this server. `?src=<stream>&media=video+audio` watches a stream,
// `?dst=<stream>&media=camera+microphone` (or `display+speaker`, `camera`,
// `microphone`, `display`) sends the browser's camera, microphone or screen
// into one, over the WebSocket dialect of /api/ws (webrtc/offer,
// webrtc/candidate, webrtc/answer). The query is read as go2rtc reads it
// (webrtc_parts.js); this page names no STUN server, so a browser and a server
// on one network meet by their own addresses, as every other page here does.
'use strict';

(function () {
  const $ = id => document.getElementById(id);
  const Magic = window.OXMagic;
  const Whip = window.OXWhip;
  const Talk = window.OXTalkParts;
  const params = new URLSearchParams(location.search);
  const wanted = Magic.plan(params.get('media'));
  const part = Magic.role(params);
  /** How long a connection may take before the page says it is still trying. */
  const SLOW_MS = 15000;

  let pc = null;
  let ws = null;
  let captured = [];
  let slow = null;
  let attempt = 0;
  /** Why the microphone of `video+audio+microphone` is not sent, while the watching goes on. */
  let silent = '';
  /** The track of that microphone. */
  let mic = null;

  function state(name) { document.body.dataset.state = name; }

  /** The notice over the video: `kind` is info, warn or bad; null hides it. */
  function say(kind, text, again) {
    const box = $('notice');
    box.hidden = !kind;
    if (!kind) return;
    box.dataset.kind = kind;
    $('message').textContent = text;
    $('again').hidden = !again;
  }

  /** What a refusal from the server means to the person. */
  function hintFor(text) {
    if (/not found/i.test(text)) {
      return text + ' - this server has no stream of that name' + (part && part.part === 'dst' ? ': add it first (Add, or a stream with a publisher: source)' : '') + '.';
    }
    return text;
  }

  function stop() {
    clearTimeout(slow);
    if (ws) { ws.onclose = null; ws.onerror = null; try { ws.close(); } catch (_) { /* already closed */ } ws = null; }
    if (pc) { pc.onconnectionstatechange = null; pc.onicecandidate = null; try { pc.close(); } catch (_) { /* already closed */ } pc = null; }
    for (const track of captured) track.stop();
    captured = [];
    mic = null;
    $('video').srcObject = null;
  }

  function fail(text) {
    stop();
    state('failed');
    say('bad', text, true);
  }

  async function grab(what, ask) {
    try {
      return (await ask()).getTracks();
    } catch (error) {
      throw new Error(Magic.captureError(error, what));
    }
  }

  /** What the page needs of the browser before it captures, empty when it has it. */
  function blocked(needs) {
    const media = navigator.mediaDevices;
    return Whip.secureNotice({
      isSecureContext: window.isSecureContext,
      protocol: location.protocol,
      host: location.host,
      userMedia: !!media && typeof media.getUserMedia === 'function',
      displayMedia: !!media && typeof media.getDisplayMedia === 'function',
      peerConnection: typeof window.RTCPeerConnection === 'function',
    }, needs);
  }

  /** The microphone of two-way audio: what stops it is said, and the watching goes on. */
  async function talkTrack() {
    silent = blocked({ user: true });
    if (silent) return [];
    try {
      const tracks = await grab('microphone', () => navigator.mediaDevices.getUserMedia(Talk.constraints()));
      mic = tracks[0] || null;
      return tracks;
    } catch (error) {
      silent = error.message;
      return [];
    }
  }

  /** The camera, the microphone or the screen the query names, as tracks. */
  async function capture() {
    const media = navigator.mediaDevices;
    const tracks = [];
    silent = '';
    if (wanted.talk) {
      if (wanted.user.video) tracks.push(...await grab('camera', () => media.getUserMedia({ video: true })));
      tracks.push(...await talkTrack());
    } else if (wanted.user) {
      const what = wanted.user.video && wanted.user.audio ? 'camera and microphone' : wanted.user.video ? 'camera' : 'microphone';
      tracks.push(...await grab(what, () => media.getUserMedia(wanted.user)));
    }
    if (wanted.display) {
      tracks.push(...await grab('screen', () => media.getDisplayMedia(wanted.display)));
    }
    return tracks;
  }

  /** What the server says of the microphone: a refusal or an end is shown and lets it go. */
  function heard(line) {
    if (!line || !line.over) return;
    silent = line.text;
    if (mic) mic.stop();
    if (pc && pc.connectionState === 'connected') say('warn', silent);
  }

  async function connect() {
    const mine = ++attempt;
    stop();
    state('connecting');
    say('info', Magic.describe(wanted) + '...');
    pc = new RTCPeerConnection({ iceServers: [], bundlePolicy: 'max-bundle' });
    const mypc = pc;
    const preview = [];
    try {
      captured = await capture();
    } catch (error) {
      if (mine === attempt) fail(error.message);
      return;
    }
    if (mine !== attempt) { for (const track of captured) track.stop(); return; }
    for (const track of captured) {
      mypc.addTransceiver(track, { direction: 'sendonly' });
      if (track.kind === 'video') preview.push(track);
      track.addEventListener('ended', () => { if (mine === attempt && pc === mypc) fail('The ' + (track.kind === 'video' ? 'picture' : 'sound') + ' being sent stopped: the device was taken or the sharing was ended.'); });
    }
    for (const kind of wanted.receive) preview.push(mypc.addTransceiver(kind, { direction: 'recvonly' }).receiver.track);
    $('video').srcObject = new MediaStream(preview);
    $('video').play().catch(() => { /* the controls start it */ });

    const socket = new WebSocket(Magic.socketUrl(location.href, location.search));
    ws = socket;
    const queued = [];
    let offered = false;
    const send = message => { if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify(message)); };
    // Candidates wait until the offer has gone: the server reads them after it.
    mypc.onicecandidate = event => {
      if (!event.candidate) return;
      const message = { type: 'webrtc/candidate', value: event.candidate.candidate };
      if (offered) send(message); else queued.push(message);
    };
    mypc.onconnectionstatechange = () => {
      if (pc !== mypc) return;
      const now = mypc.connectionState;
      if (now === 'connected') {
        clearTimeout(slow);
        state('live');
        say(silent ? 'warn' : null, silent);
      } else if (now === 'disconnected') {
        say('warn', 'The connection is lost; waiting for it to come back.');
      } else if (now === 'failed') {
        fail('The connection failed: the server could not be reached over UDP from this browser.');
      }
    };
    socket.onopen = async () => {
      try {
        await mypc.setLocalDescription(await mypc.createOffer());
        send({ type: 'webrtc/offer', value: mypc.localDescription.sdp });
        offered = true;
        queued.splice(0).forEach(send);
      } catch (error) {
        if (mine === attempt) fail('The offer could not be made: ' + error.message);
      }
    };
    socket.onmessage = async event => {
      let message;
      try { message = JSON.parse(event.data); } catch (_) { return; }
      if (mine !== attempt || !message) return;
      if (message.type === 'webrtc/candidate') {
        if (message.value) mypc.addIceCandidate({ candidate: message.value, sdpMid: '0' }).catch(() => { /* a late or foreign candidate */ });
      } else if (message.type === 'webrtc/answer') {
        try { await mypc.setRemoteDescription({ type: 'answer', sdp: message.value }); } catch (error) { fail('The answer was refused: ' + error.message); }
      } else if (message.type === 'talk') {
        heard(Talk.stateLine(message.value));
      } else if (message.type === 'error') {
        fail(hintFor(String(message.value || 'The server refused the request')));
      }
    };
    socket.onclose = () => {
      if (mine !== attempt || pc !== mypc) return;
      if (mypc.connectionState !== 'connected') {
        fail('The server closed the socket before the picture came: it may need a sign-in (the login page), or this page\'s address is not one it allows.');
      }
    };
    slow = setTimeout(() => { if (pc === mypc && mypc.connectionState !== 'connected') say('warn', 'Still connecting: the server may be unreachable by UDP from this browser.', true); }, SLOW_MS);
  }

  function start() {
    $('again').addEventListener('click', connect);
    window.addEventListener('pagehide', stop);
    if (!part) {
      state('failed');
      say('bad', 'Name the stream: ?src=<stream> to watch it, ?dst=<stream> with media=camera+microphone or media=display+speaker to send into it.', false);
      return;
    }
    document.title = part.stream + ' - WebRTC - oxrtc';
    // A microphone beside a picture is not worth the picture: it is asked for in `capture`.
    const needs = { user: !!wanted.user && (!wanted.talk || wanted.user.video), display: !!wanted.display };
    const why = needs.user || needs.display
      ? blocked(needs)
      : (typeof window.RTCPeerConnection === 'function' ? '' : 'This browser has no WebRTC.');
    if (why) {
      state('unavailable');
      say('bad', why, false);
      return;
    }
    if (!wanted.user && !wanted.display && !wanted.receive.length) {
      state('failed');
      say('bad', 'media=' + wanted.media + ' names nothing to send or receive: use video, audio, video+audio, camera, microphone, camera+microphone, display or display+speaker.', false);
      return;
    }
    connect();
  }

  start();
})();

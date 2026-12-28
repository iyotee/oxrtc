// The self-test of the publish page: what this browser can do for publishing,
// as one block of text a person copies and sends to the owner of the server.
// Nothing leaves the browser by itself: the report is shown in the page, and the
// Copy button puts it on the clipboard. It names no device (a label is a
// fingerprint) and no address but the page's own host.
'use strict';

(function () {
  const has = (object, name) => !!object && typeof object[name] === 'function';

  /** The codecs a browser sends of `kind`, once each: `H264 (42e01f, 640c1f), VP8 ...`. */
  function senderCodecs(kind) {
    const sender = window.RTCRtpSender;
    if (!has(sender, 'getCapabilities')) return [];
    const caps = sender.getCapabilities(kind);
    const seen = new Map();
    for (const codec of (caps && caps.codecs) || []) {
      const name = String(codec.mimeType).split('/')[1];
      if (/^(rtx|red|ulpfec|flexfec-03|cn|telephone-event)$/i.test(name)) continue;
      const profile = /profile-level-id=([0-9a-f]{6})/i.exec(codec.sdpFmtpLine || '') || /profile-id=(\d+)/i.exec(codec.sdpFmtpLine || '');
      const list = seen.get(name) || [];
      if (profile && !list.includes(profile[1])) list.push(profile[1]);
      seen.set(name, list);
    }
    return [...seen].map(([name, profiles]) => name + (profiles.length ? ' (' + profiles.join(', ') + ')' : ''));
  }

  /** What this browser says it can do. A plain object: `JSON.stringify` makes the text. */
  async function report(extra) {
    const media = navigator.mediaDevices;
    const transceiver = window.RTCRtpTransceiver && window.RTCRtpTransceiver.prototype;
    let devices = { video: 0, audio: 0 };
    try {
      const list = await media.enumerateDevices();
      devices = { video: list.filter(d => d.kind === 'videoinput').length, audio: list.filter(d => d.kind === 'audioinput').length };
    } catch (_) { /* no device interface */ }
    const supported = media && has(media, 'getSupportedConstraints') ? media.getSupportedConstraints() : {};
    return Object.assign({
      page: location.host + location.pathname,
      browser: navigator.userAgent,
      secureContext: !!window.isSecureContext,
      touch: navigator.maxTouchPoints || 0,
      screen: window.screen.width + 'x' + window.screen.height + ' at ' + (window.devicePixelRatio || 1),
      getUserMedia: has(media, 'getUserMedia'),
      getDisplayMedia: has(media, 'getDisplayMedia'),
      peerConnection: typeof window.RTCPeerConnection === 'function',
      setCodecPreferences: !!transceiver && has(transceiver, 'setCodecPreferences'),
      setParameters: !!window.RTCRtpSender && has(window.RTCRtpSender.prototype, 'setParameters'),
      replaceTrack: !!window.RTCRtpSender && has(window.RTCRtpSender.prototype, 'replaceTrack'),
      wakeLock: 'wakeLock' in navigator,
      audioContext: typeof window.AudioContext === 'function',
      facingMode: !!supported.facingMode,
      devices,
      videoCodecs: senderCodecs('video'),
      audioCodecs: senderCodecs('audio'),
    }, extra || {});
  }

  /** Wires the page's Run and Copy buttons; `live()` says what the page shows now (state, numbers, message). */
  function wire(nodes, live) {
    const out = nodes['selftest-out'];
    nodes['selftest-run'].addEventListener('click', async () => {
      const text = JSON.stringify(await report({ page_state: live() }), null, 2);
      out.textContent = text;
      nodes['selftest-copy'].disabled = false;
    });
    nodes['selftest-copy'].addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(out.textContent);
        nodes['selftest-copy'].textContent = 'Copied';
      } catch (_) {
        // No clipboard (an insecure page): the text is selected for the person to copy.
        const range = document.createRange();
        range.selectNodeContents(out);
        const selection = window.getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
        nodes['selftest-copy'].textContent = 'Selected: copy it';
      }
    });
  }

  window.OXSelfTest = { report, wire };
})();

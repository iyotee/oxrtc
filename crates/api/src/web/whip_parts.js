// The pure half of the browser's WHIP publisher (whip.js): the order of the
// codecs an offer lists, what a refusal means to the person, the late-candidate
// fragment of RFC 8840 and the reading of `getStats()`. No network, no
// peer connection: the page and the tests call these alone.
'use strict';

(function () {
  /** The pauses before a new attempt: 1, 2, 4, 8, 16 s, then 30 s. */
  const BACKOFF_MS = [1000, 2000, 4000, 8000, 16000, 30000];

  const VIDEO_ORDER = ['video/h264', 'video/h265', 'video/vp9', 'video/av1', 'video/vp8'];
  const AUDIO_ORDER = ['audio/opus', 'audio/g722', 'audio/pcma', 'audio/pcmu'];
  /** What goes with a codec and is not one: retransmission, redundancy, comfort noise, DTMF. */
  const COMPANIONS = /^(video|audio)\/(rtx|red|ulpfec|flexfec-03|cn|telephone-event)$/;
  const LABELS = {
    'video/h264': 'H.264', 'video/h265': 'H.265', 'video/vp9': 'VP9', 'video/av1': 'AV1', 'video/vp8': 'VP8',
    'audio/opus': 'Opus', 'audio/g722': 'G.722', 'audio/pcma': 'G.711 A-law (PCMA)', 'audio/pcmu': 'G.711 mu-law (PCMU)',
  };

  /** The pause before attempt `n` (0 is the first retry). */
  function backoffMs(n) {
    return BACKOFF_MS[Math.min(Math.max(0, n), BACKOFF_MS.length - 1)];
  }

  const mimeOf = codec => String(codec.mimeType || '').toLowerCase();

  /**
   * The codecs of `kind` in the order the offer should list them, from what
   * the browser can send (`RTCRtpSender.getCapabilities(kind).codecs`).
   * `pinned` (a MIME type, e.g. `video/VP9`) keeps that one codec and what
   * goes with it; null orders them all: H.264, H.265, VP9, AV1, VP8 for
   * video, Opus, G.722, PCMA, PCMU for audio, those the table does not name
   * after, and the companions last. Within H.264 the packetization mode 1
   * (the one every server reads) comes first.
   */
  function orderCodecs(codecs, kind, pinned) {
    const order = kind === 'audio' ? AUDIO_ORDER : VIDEO_ORDER;
    const want = pinned ? String(pinned).toLowerCase() : null;
    const rank = codec => {
      const mime = mimeOf(codec);
      if (COMPANIONS.test(mime)) return order.length + 1;
      const at = order.indexOf(mime);
      return at < 0 ? order.length : at;
    };
    const mode1 = codec => (/packetization-mode=1/.test(codec.sdpFmtpLine || '') ? 0 : 1);
    return codecs
      .map((codec, index) => ({ codec, index }))
      .filter(({ codec }) => !want || mimeOf(codec) === want || COMPANIONS.test(mimeOf(codec)))
      .sort((a, b) => rank(a.codec) - rank(b.codec) || mode1(a.codec) - mode1(b.codec) || a.index - b.index)
      .map(({ codec }) => codec);
  }

  /** The codec kinds a browser sends, once each, in the order they would be offered: `[{ mime, label }]`. */
  function codecChoices(kind) {
    const sender = window.RTCRtpSender;
    if (!sender || typeof sender.getCapabilities !== 'function') return [];
    const caps = sender.getCapabilities(kind);
    const seen = new Set();
    const out = [];
    for (const codec of orderCodecs((caps && caps.codecs) || [], kind, null)) {
      const mime = mimeOf(codec);
      if (COMPANIONS.test(mime) || seen.has(mime)) continue;
      seen.add(mime);
      out.push({ mime: codec.mimeType, label: LABELS[mime] || codec.mimeType.split('/')[1] });
    }
    return out;
  }

  const SDP_LIMIT = 262144;
  const PAYLOAD_LIMIT = 128;
  /** The payload types an offer may leave without an `a=rtpmap` line (RFC 3551). */
  const STATIC_NAMES = { 0: 'pcmu', 8: 'pcma', 9: 'g722' };

  /** One media section of an offer rewritten in the codec order wanted (see `reorderOffer`). */
  function reorderSection(section, kind, want) {
    const order = kind === 'audio' ? AUDIO_ORDER : VIDEO_ORDER;
    const head = section[0].split(' ');
    const types = head.slice(3);
    if (types.length < 2 || types.length > PAYLOAD_LIMIT || !types.every(type => /^\d{1,3}$/.test(type))) return section;
    const name = new Map();
    const apt = new Map();
    const mode1 = new Set();
    for (const line of section) {
      const map = /^a=rtpmap:(\d+) ([^/\s]+)/.exec(line);
      if (map) name.set(map[1], map[2].toLowerCase());
      const fmtp = /^a=fmtp:(\d+) (.*)$/.exec(line);
      if (fmtp) {
        const target = /(?:^|;\s*)apt=(\d+)/.exec(fmtp[2]);
        if (target) apt.set(fmtp[1], target[1]);
        if (/packetization-mode=1(?:;|$)/.test(fmtp[2])) mode1.add(fmtp[1]);
      }
    }
    const mime = type => kind + '/' + (name.get(type) || STATIC_NAMES[type] || '?');
    const companion = type => COMPANIONS.test(mime(type));
    const primaries = types.filter(type => !companion(type));
    const keep = new Set(primaries.filter(type => !want || mime(type) === want));
    // A pinned codec that this browser's offer does not hold leaves the section as it is: the caller reports it.
    if (want && !keep.size) return section;
    const rank = type => { const at = order.indexOf(mime(type)); return at < 0 ? order.length : at; };
    const sorted = primaries.filter(type => keep.has(type))
      .map((type, index) => ({ type, index }))
      .sort((a, b) => rank(a.type) - rank(b.type) || Number(!mode1.has(a.type)) - Number(!mode1.has(b.type)) || a.index - b.index)
      .map(({ type }) => type);
    const final = [];
    for (const type of sorted) {
      final.push(type);
      for (const other of types) if (apt.get(other) === type && mime(other) === kind + '/rtx') final.push(other);
    }
    // Retransmission of a codec dropped goes with it; redundancy goes when a codec is pinned; the rest stays, last.
    for (const type of types) {
      if (final.includes(type) || !companion(type)) continue;
      const id = mime(type);
      if (id === kind + '/rtx') continue;
      if (want && id === kind + '/red') continue;
      final.push(type);
    }
    const dropped = new Set(types.filter(type => !final.includes(type)));
    const lines = section.slice(1).filter(line => {
      const own = /^a=(?:rtpmap|fmtp|rtcp-fb):(\d+)\s/.exec(line);
      return !(own && dropped.has(own[1]));
    });
    return [head.slice(0, 3).concat(final).join(' ')].concat(lines);
  }

  /**
   * The offer's media sections of `kind` with their payload types in the order
   * the page wants, for a browser whose transceivers have no
   * `setCodecPreferences` (the same order as `orderCodecs`: H.264 first, the
   * packetization mode 1 before the others, retransmission after its codec).
   * `pinned` (a MIME type) leaves that codec alone, with its retransmission.
   * Bounded: an SDP over 256 KB, a section with over 128 payload types, one
   * with a type that is not a number, or a pinned codec the offer lacks, comes
   * back unchanged. Never throws.
   */
  function reorderOffer(sdp, kind, pinned) {
    const text = String(sdp);
    if (text.length > SDP_LIMIT || (kind !== 'video' && kind !== 'audio')) return text;
    const eol = text.includes('\r\n') ? '\r\n' : '\n';
    const lines = text.split(/\r?\n/);
    const starts = [];
    lines.forEach((line, index) => { if (line.startsWith('m=')) starts.push(index); });
    if (!starts.length) return text;
    const want = pinned ? String(pinned).toLowerCase() : null;
    const out = lines.slice(0, starts[0]);
    starts.forEach((begin, n) => {
      const section = lines.slice(begin, n + 1 < starts.length ? starts[n + 1] : lines.length);
      out.push(...(section[0].startsWith('m=' + kind + ' ') ? reorderSection(section, kind, want) : section));
    });
    return out.join(eol);
  }

  /** The codecs an offer lists, by media: `{ video: ['H264', ...], audio: [...] }`. */
  function offeredCodecs(sdp) {
    const out = { video: [], audio: [] };
    let kind = null;
    for (const line of String(sdp).split(/\r?\n/)) {
      const media = /^m=(audio|video) /.exec(line);
      if (media) { kind = media[1]; continue; }
      const map = /^a=rtpmap:\d+ ([^/\s]+)/.exec(line);
      if (map && kind && !COMPANIONS.test(kind + '/' + map[1].toLowerCase()) && !out[kind].includes(map[1])) out[kind].push(map[1]);
    }
    return out;
  }

  /**
   * The kinds of media an answer turns down (a media section with port 0, or
   * `a=inactive`: how the server refuses the section that tags the bundle):
   * `['video']`.
   */
  function rejectedKinds(answer) {
    const out = [];
    let kind = null;
    const refuse = () => { if (kind && !out.includes(kind)) out.push(kind); };
    for (const line of String(answer).split(/\r?\n/)) {
      if (line.startsWith('m=')) {
        const media = /^m=(audio|video) (\d+) /.exec(line);
        kind = media ? media[1] : null;
        if (media && media[2] === '0') refuse();
      } else if (line === 'a=inactive') {
        refuse();
      }
    }
    return out;
  }

  /** What a person can do about the server's refusal `status`. */
  function hintFor(status, offer) {
    switch (status) {
      case 401: case 403: return 'The server asks for a credential this page does not hold: log in again.';
      case 404: return 'This server has no such stream. Add the stream with a publisher source on the add page (a source of publisher:), or ask the operator to allow publishing to new streams.';
      case 409: return 'Another publisher holds this stream. Stop it first, or publish under another name.';
      case 406: {
        const codecs = offeredCodecs(offer);
        const list = ['video', 'audio'].filter(k => codecs[k].length).map(k => k + ': ' + codecs[k].join(', ')).join('; ');
        return 'The server could not use any codec this page offered (' + (list || 'none') + '). Choose another codec, or one the server takes.';
      }
      case 429: case 503: return 'The server is busy or has reached its limit; this page tries again.';
      default: return '';
    }
  }

  /** The fragment of RFC 8840 that sends late candidates: credentials, then each media's candidates. */
  function sdpFragment(ufrag, pwd, byMid) {
    const lines = ['a=ice-ufrag:' + ufrag, 'a=ice-pwd:' + pwd];
    for (const [mid, candidates] of byMid) {
      lines.push('m=application 9 UDP/TLS/RTP/SAVPF 0', 'a=mid:' + mid);
      for (const candidate of candidates) lines.push('a=' + candidate.replace(/^a=/, ''));
    }
    return lines.join('\r\n') + '\r\n';
  }

  /** The ICE password of the session description `sdp` (the first one: bundled media share it). */
  function icePwd(sdp) {
    const found = /^a=ice-pwd:(\S+)/m.exec(String(sdp));
    return found ? found[1] : '';
  }

  /**
   * Reads what `getStats()` returned into the numbers a person reads.
   * `previous` is the object this returned last time (or null): the rates
   * are the difference between the two.
   */
  function summarise(report, previous, now) {
    const stats = [];
    report.forEach(entry => stats.push(entry));
    const byId = new Map(stats.map(entry => [entry.id, entry]));
    const out = { at: now, bytes: { video: 0, audio: 0 }, video: null, audio: null, rttMs: null };
    for (const entry of stats) {
      if (entry.type === 'outbound-rtp' && (entry.kind === 'video' || entry.kind === 'audio')) {
        const kind = entry.kind;
        out.bytes[kind] += entry.bytesSent || 0;
        const codec = byId.get(entry.codecId);
        const seen = out[kind] || { codec: '', width: 0, height: 0, fps: 0, lost: 0, kbps: null };
        if (codec && codec.mimeType) seen.codec = codec.mimeType.split('/')[1];
        if (entry.frameWidth) { seen.width = entry.frameWidth; seen.height = entry.frameHeight; }
        if (typeof entry.framesPerSecond === 'number') seen.fps = Math.max(seen.fps, entry.framesPerSecond);
        out[kind] = seen;
      } else if (entry.type === 'remote-inbound-rtp' && (entry.kind === 'video' || entry.kind === 'audio')) {
        const seen = out[entry.kind] || { codec: '', width: 0, height: 0, fps: 0, lost: 0, kbps: null };
        seen.lost += entry.packetsLost || 0;
        out[entry.kind] = seen;
        if (typeof entry.roundTripTime === 'number') out.rttMs = Math.round(entry.roundTripTime * 1000);
      } else if (entry.type === 'candidate-pair' && entry.nominated && entry.state === 'succeeded'
        && out.rttMs === null && typeof entry.currentRoundTripTime === 'number') {
        out.rttMs = Math.round(entry.currentRoundTripTime * 1000);
      }
    }
    if (previous && now > previous.at) {
      for (const kind of ['video', 'audio']) {
        if (out[kind] && out.bytes[kind] >= previous.bytes[kind]) {
          out[kind].kbps = Math.round(((out.bytes[kind] - previous.bytes[kind]) * 8) / (now - previous.at));
        }
      }
    }
    return out;
  }

  /**
   * Why this page cannot capture, in plain words, or '' when it can. `env` is
   * what the browser says (`isSecureContext`, `protocol`, `host`, `userMedia`,
   * `displayMedia`, `peerConnection`), `needs` what the page will ask for
   * (`user`: a camera or a microphone, `display`: the screen).
   */
  function secureNotice(env, needs) {
    if (!env.isSecureContext) {
      return 'The browser allows a camera, a microphone or a screen only on a secure page: https, or localhost. This page is served over '
        + String(env.protocol).replace(':', '') + ' from ' + env.host + '. Two ways out: open it on this machine as localhost:<port> or 127.0.0.1:<port>, or serve it over '
        + 'https - api.tls_listen with api.tls_cert and api.tls_key (a self-signed certificate is accepted once in the browser), or a TLS reverse proxy in front of oxrtc (see SECURITY.md).';
    }
    if (needs.user && !env.userMedia) return 'This browser has no camera or microphone interface (getUserMedia).';
    if (needs.display && !env.displayMedia) return 'This browser cannot share a screen (getDisplayMedia).';
    if (!env.peerConnection) return 'This browser has no WebRTC.';
    return '';
  }

  window.OXWhip = { reorderOffer, rejectedKinds, mimeOf, backoffMs, orderCodecs, codecChoices, offeredCodecs, hintFor, sdpFragment, icePwd, summarise, secureNotice };
})();

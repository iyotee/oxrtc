// Every address this server serves a stream at, each with a copy button.
'use strict';

(function () {
  const { el, fill, q } = OX;
  const box = document.getElementById('links');

  /** One address: what it is, what reads it, the address, Copy and Open. */
  function link(what, note, address, open) {
    const id = 'link-' + Math.random().toString(36).slice(2, 10);
    const field = el('input', { id, type: 'text', readOnly: true, value: address, spellcheck: 'false', onfocus: ev => ev.target.select() });
    return el('div', { class: 'link' },
      el('label', { class: 'what', for: id }, what, note ? el('small', { text: note }) : null),
      field,
      el('div', { class: 'row' },
        OX.copyButton(() => address, 'Copy the address of ' + what),
        open === false ? null : el('a', { class: 'button small', href: address, target: '_blank', rel: 'noopener' }, 'Open')));
  }

  function section(title, ...links) {
    return [el('h2', { text: title }), el('div', { class: 'links' }, links)];
  }

  /** go2rtc's four "WebRTC Magic" choices, with the words its links page gives each. */
  const MAGIC = [
    ['video+audio', 'video+audio = simple viewer'],
    ['video+audio+microphone', 'video+audio+microphone = two way audio from camera'],
    ['camera+microphone', 'camera+microphone = stream from browser'],
    ['display+speaker', 'display+speaker = broadcast software'],
  ];
  let media = MAGIC[0][0];

  /** The radio buttons and the webrtc.html link of the one chosen (go2rtc's rule for `src` and `dst`). */
  function magic(src, api) {
    const out = el('div', { class: 'links' });
    const draw = () => {
      const note = OXMagic.plan(media).talk
        ? 'watch the stream and talk to its camera\'s speaker (a secure page: localhost or https)'
        : OXMagic.pageLink('', media).startsWith('webrtc.html?src') ? 'watch the stream over WebRTC, no player of this server' : 'send this browser\'s camera, microphone or screen into the stream';
      fill(out, link('webrtc.html', note, api(OXMagic.pageLink(q(src), media))));
    };
    const radios = el('div', { class: 'toolbar', role: 'radiogroup', 'aria-label': 'What the WebRTC page does' }, MAGIC.map(([value, text]) =>
      el('label', { class: 'inline' }, el('input', { type: 'radio', name: 'webrtc', value, checked: value === media }), text)));
    radios.addEventListener('change', ev => { media = ev.target.value; draw(); });
    draw();
    return [radios, out];
  }

  /** What a program that publishes needs: the page, the WHIP address and a command for each client. */
  function publishing(src, api) {
    const s = q(src);
    const endpoint = api('api/webrtc?dst=' + s);
    return section('Publish into this stream',
      link('Publish page', 'this browser\'s camera, microphone or screen', api('publish.html?dst=' + s)),
      link('WHIP address', 'OBS: Service WHIP, this as Server, the API token as Bearer Token; any WHIP client (RFC 9725)', endpoint, false),
      link('FFmpeg', 'FFmpeg 8 built with the whip muxer', 'ffmpeg -re -i input.mp4 -c:v libx264 -preset veryfast -tune zerolatency -c:a libopus -f whip "' + endpoint + '"', false),
      link('GStreamer', 'whipclientsink (gst-plugin-webrtc); signaller::auth-token carries the API token', 'gst-launch-1.0 -e videotestsrc is-live=true ! videoconvert ! whipclientsink signaller::whip-endpoint="' + endpoint + '"', false));
  }

  // The `paths:` entry that covers the stream, when one does (the dry run's answer).
  let entry = null;

  function render(src, info, publisher) {
    const base = new URL('.', location.href).href;
    const api = path => new URL(path, base).href;
    const s = q(src);
    const host = location.hostname;
    const listen = info && info.rtsp && info.rtsp.listen ? String(info.rtsp.listen) : '';
    const port = (/(\d+)$/.exec(listen) || [])[1] || '8554';
    const rtsp = 'rtsp://' + host + ':' + port + '/' + src;
    const ws = OX.wsUrl('api/ws?src=' + s);
    fill(box,
      el('p', {}, 'Stream ', el('strong', { text: src }), ' · ', el('a', { href: 'stream.html?src=' + s }, 'play it here'),
        ' · ', el('a', { href: 'api/streams?src=' + s }, 'its state'), ' · ', el('a', { href: 'net.html?src=' + s }, 'its connections')),
      entry ? el('p', { class: 'muted' }, 'Served by the ', entry.kind === 'plain' ? 'entry ' : entry.kind === 'all_others' ? 'entry ' : 'pattern ',
        el('code', { text: entry.conf_name }), entry.captures.length ? [' with ', entry.captures.map((c, i) => el('span', {}, el('code', { text: '$G' + (i + 1) }), ' = ', el('code', { text: c }), ' '))] : null,
        el('a', { href: 'paths.html' }, 'the paths table')) : null,
      section('This server\'s player',
        link('Player', 'WebRTC, then MSE, then HLS, then MJPEG, by what the browser can do', api('stream.html?src=' + s)),
        link('Player, WebRTC', 'every browser; H.264, Opus, G.711 (H.265 in Safari)', api('stream.html?src=' + s + '&mode=webrtc')),
        link('Player, MSE', 'Chrome, Edge, Firefox, Safari on a Mac or iPad, iOS 17.1 and later', api('stream.html?src=' + s + '&mode=mse')),
        link('Player, HLS', 'every browser: its own HLS, or read over MSE', api('stream.html?src=' + s + '&mode=hls')),
        link('Player, MJPEG', 'every browser; a camera\'s own JPEG, any other encoded once', api('stream.html?src=' + s + '&mode=mjpeg'))),
      section('WebRTC',
        link('WHEP', 'POST an SDP offer (application/sdp), answered 201 with the session\'s address (RFC 9725)', api('api/webrtc?src=' + s), false),
        link('WebSocket', 'go2rtc\'s API: webrtc/offer, mse, hls, mjpeg, mp4 (Home Assistant, the WebRTC Camera card)', ws, false)),
      section('WebRTC Magic', ...magic(src, api)),
      publisher ? publishing(src, api) : [],
      section('MP4 and HLS',
        link('stream.mp4', 'fragmented MP4: H.264, H.265, AAC', api('api/stream.mp4?src=' + s)),
        link('stream.mp4, any sound', 'H.264, H.265, AAC, Opus, FLAC (G.711 and PCM as FLAC)', api('api/stream.mp4?src=' + s + '&mp4=all')),
        link('frame.mp4', 'one keyframe as an MP4 file', api('api/frame.mp4?src=' + s)),
        link('stream.aac', 'the AAC track as ADTS: an <audio> plays it (404 when the stream has none)', api('api/stream.aac?src=' + s)),
        link('stream.ts', 'MPEG-TS over HTTP, endless: ffplay, VLC, mpegts.js (H.264, H.265, AAC; audio=opus too)', api('api/stream.ts?src=' + s)),
        link('stream.m3u8, MPEG-TS', 'HLS in MPEG-TS: H.264, H.265, AAC', api('api/stream.m3u8?src=' + s)),
        link('stream.m3u8, fMP4', 'HLS in fragmented MP4, Low-Latency parts', api('api/stream.m3u8?src=' + s + '&mp4')),
        link('stream.mpd', 'DASH (dash.js, FFmpeg)', api('api/stream.mpd?src=' + s))),
      section('JPEG',
        link('stream.mjpeg', 'Motion JPEG: an <img> plays it', api('api/stream.mjpeg?src=' + s)),
        link('frame.jpeg', 'one picture (width= and height= shape it, as go2rtc)', api('api/frame.jpeg?src=' + s)),
        link('frame.jpeg, 320 wide', 'a thumbnail', api('api/frame.jpeg?src=' + s + '&width=320'))),
      section('RTSP',
        link('RTSP', 'every track; rtsp.username and rtsp.password when the file sets them', rtsp, false),
        link('RTSP, one picture and one sound', 'go2rtc\'s default query', rtsp + '?video&audio', false),
        link('RTSP for MP4 recording', 'H.264, H.265, AAC (Frigate, Home Assistant)', rtsp + '?mp4', false),
        link('FFplay', 'a command line that plays it with little delay', 'ffplay -fflags nobuffer -flags low_delay -rtsp_transport tcp "' + rtsp + '"', false)),
      section('Recordings',
        link('Recordings page', 'the days it was recorded, a timeline to click, a clip to download', api('recordings.html?src=' + s)),
        link('list', 'the spans of what is recorded, JSON (MediaMTX\'s playback list)', api('api/recordings/list?src=' + s)),
        link('get', 'a range as fragmented MP4: start= (RFC 3339) and duration= are required, filename= downloads it', api('api/recordings/get?src=' + s + '&start=' + q(new Date(Date.now() - 600000).toISOString()) + '&duration=60'))),
      section('The API',
        link('State', 'the stream\'s sources and viewers, JSON', api('api/streams?src=' + s)),
        link('Probe', 'opens the stream to list its tracks', api('api/streams?src=' + s + '&video=all&audio=all')),
        link('Graph', 'Graphviz', api('api/streams.dot?src=' + s))));
  }

  const src = OX.params.get('src');
  if (!src) {
    fill(box, el('p', { class: 'notice' }, 'No stream named. Pick one on the ', el('a', { href: 'index.html' }, 'Streams'), ' page.'));
    return;
  }
  document.title = 'Links of ' + src + ' - oxrtc';
  document.getElementById('title').textContent = 'Links of ' + src;
  render(src, null, false);
  let server = null;
  let publisher = false;
  const again = () => render(src, server, publisher);
  OX.ready.then(info => { server = info; again(); });
  OX.json('api/paths/resolve?name=' + q(src)).then(found => {
    if (found.conf_name) { entry = found; again(); }
  }, () => { /* no path table in this build, or too many questions: the page reads without it */ });
  // A stream with a place for a publisher gets the links of a client that publishes.
  OX.json('api/streams?src=' + q(src)).then(stream => {
    publisher = (stream.sources || []).some(s => String(s.url || '').startsWith('publisher:'));
    if (publisher) again();
  }, () => { /* the page reads without it */ });
})();

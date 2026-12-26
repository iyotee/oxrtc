// The pure half of webrtc.html, go2rtc's "WebRTC Magic" page: what the `media`
// query asks for, the link each choice of links.html generates, and the words
// for a capture that failed. No DOM, no network: the page and the tests call
// these alone.
'use strict';

(function () {
  /** What the page does with no `media` (go2rtc's: a plain viewer). */
  const DEFAULT_MEDIA = 'video+audio';

  /**
   * Whether the server takes a microphone sent to a camera (F12). The page
   * leaves the microphone out and says so until it does.
   */
  const TWO_WAY_AUDIO = false;

  /**
   * Reads the `media` value as go2rtc's page does: `camera` and `microphone`
   * are taken from `getUserMedia`, `display` from `getDisplayMedia` (with the
   * screen's sound only when `speaker` is there), `video` and `audio` are
   * received. A microphone beside a received picture is two-way audio.
   */
  function plan(media) {
    const text = String(media || DEFAULT_MEDIA);
    const receive = ['video', 'audio'].filter(kind => text.indexOf(kind) >= 0);
    const camera = /camera/.test(text);
    const microphone = /microphone/.test(text);
    const talk = microphone && receive.length > 0;
    const sent = microphone && (!talk || TWO_WAY_AUDIO);
    return {
      media: text,
      user: camera || sent ? { video: camera, audio: sent } : null,
      display: text.indexOf('display') >= 0 ? { video: true, audio: text.indexOf('speaker') >= 0 } : null,
      receive,
      talk,
      talkLeftOut: talk && !TWO_WAY_AUDIO,
    };
  }

  /** Whether `plan` asks the browser for a device or a screen. */
  function captures(wanted) {
    return !!(wanted.user || wanted.display);
  }

  /** What the page does, in a few words (the title of the page and its status). */
  function describe(wanted) {
    const parts = [];
    if (wanted.user) parts.push([wanted.user.video ? 'camera' : '', wanted.user.audio ? 'microphone' : ''].filter(Boolean).join(' and '));
    if (wanted.display) parts.push('screen' + (wanted.display.audio ? ' and its sound' : ''));
    if (parts.length) return 'Sending the ' + parts.join(' and the ');
    return wanted.receive.length ? 'Receiving ' + wanted.receive.join(' and ') : 'Nothing to send or receive';
  }

  /**
   * The link links.html makes for a choice of the radio buttons, go2rtc's
   * rule: `src` when the value names video (or is `audio`), else `dst`.
   */
  function pageLink(stream, media) {
    const direction = media.indexOf('video') >= 0 || media === 'audio' ? 'src' : 'dst';
    return 'webrtc.html?' + direction + '=' + stream + '&media=' + media;
  }

  /** What went wrong in a capture, in plain words (`error` is a DOMException or any error). */
  function captureError(error, what) {
    const name = error && error.name ? error.name : '';
    if (name === 'NotAllowedError' || name === 'SecurityError') {
      return 'The browser did not allow the ' + what + '. Allow it in the address bar, then load the page again.';
    }
    if (name === 'NotFoundError' || name === 'OverconstrainedError') return 'This computer has no ' + what + ' to use.';
    if (name === 'NotReadableError' || name === 'AbortError') return 'The ' + what + ' is busy or cannot be opened: another program may hold it.';
    return 'The ' + what + ' could not be opened' + (error && error.message ? ': ' + error.message : '.');
  }

  /** The address of the server's socket for `search` (the page's own query, as go2rtc forwards it). */
  function socketUrl(base, search) {
    const url = new URL('api/ws' + search, base);
    url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
    return url.href;
  }

  /** The stream the page is for and the part it plays: `src` to watch, `dst` to send; `src` wins when both (the server's rule). */
  function role(params) {
    if (params.has('src')) return { part: 'src', stream: params.get('src') };
    if (params.has('dst')) return { part: 'dst', stream: params.get('dst') };
    return null;
  }

  window.OXMagic = { DEFAULT_MEDIA, TWO_WAY_AUDIO, plan, captures, describe, pageLink, captureError, socketUrl, role };
})();

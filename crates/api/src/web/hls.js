// A small HLS reader over Media Source Extensions, for a browser that has
// MSE and no HLS of its own (Chrome, Edge and Firefox on a computer): it
// reads this server's fMP4 playlists (`stream.m3u8?...&mp4`), appends the
// init segment, then each complete segment in order, from the newest. No
// part is read: the server's Low-Latency parts are for players that want them.
'use strict';

(function () {
  const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));

  /** A playlist's lines, its tags and their URIs. */
  function parse(text, base) {
    const lines = text.split(/\r?\n/).map(l => l.trim()).filter(Boolean);
    if (lines[0] !== '#EXTM3U') throw new Error('not an HLS playlist');
    const out = { variants: [], segments: [], init: null, sequence: 0, target: 1, ended: false };
    let pendingVariant = null;
    let pendingSegment = false;
    for (const line of lines) {
      if (line.startsWith('#EXT-X-STREAM-INF:')) {
        const codecs = /CODECS="([^"]*)"/.exec(line);
        pendingVariant = { codecs: codecs ? codecs[1] : '' };
      } else if (line.startsWith('#EXT-X-MAP:')) {
        const uri = /URI="([^"]*)"/.exec(line);
        if (uri) out.init = new URL(uri[1], base).href;
      } else if (line.startsWith('#EXT-X-MEDIA-SEQUENCE:')) {
        out.sequence = parseInt(line.slice(22), 10) || 0;
      } else if (line.startsWith('#EXT-X-TARGETDURATION:')) {
        out.target = parseFloat(line.slice(22)) || 1;
      } else if (line.startsWith('#EXT-X-ENDLIST')) {
        out.ended = true;
      } else if (line.startsWith('#EXTINF:')) {
        pendingSegment = true;
      } else if (!line.startsWith('#')) {
        const uri = new URL(line, base).href;
        if (pendingVariant) {
          out.variants.push(Object.assign(pendingVariant, { uri }));
          pendingVariant = null;
        } else if (pendingSegment) {
          out.segments.push({ uri, sequence: out.sequence + out.segments.length });
          pendingSegment = false;
        }
      }
    }
    return out;
  }

  async function fetchText(url, signal) {
    const response = await fetch(url, { cache: 'no-store', credentials: 'same-origin', signal });
    if (!response.ok) throw new Error('HLS: ' + response.status + ' ' + (await response.text()).trim());
    return response.text();
  }

  async function fetchBytes(url, signal) {
    const response = await fetch(url, { cache: 'no-store', credentials: 'same-origin', signal });
    if (!response.ok) throw new Error('HLS: a segment answered ' + response.status);
    return response.arrayBuffer();
  }

  /** MSE's name of an HLS codec string (FLAC is `fLaC` in a playlist). */
  function mseCodecs(codecs) {
    return codecs.split(',').map(c => c.trim()).filter(Boolean).map(c => (c === 'fLaC' ? 'flac' : c)).join(',');
  }

  class Reader {
    /**
     * Plays `url` (a master or media playlist) in `video`; `onFail` is
     * called once if it stops after it started.
     */
    constructor(video, url, onFail) {
      this.video = video;
      this.url = new URL(url, document.baseURI).href;
      this.onFail = onFail;
      this.abort = new AbortController();
      this.objectUrl = null;
      this.codecs = '';
      this.segments = 0;
    }

    /** Resolves once the first segment is appended. */
    async start() {
      const signal = this.abort.signal;
      let playlist = parse(await fetchText(this.url, signal), this.url);
      let media = this.url;
      if (playlist.variants.length) {
        const variant = playlist.variants[0];
        this.codecs = mseCodecs(variant.codecs);
        media = variant.uri;
        playlist = parse(await fetchText(media, signal), media);
      }
      const Source = window.ManagedMediaSource || window.MediaSource;
      if (!Source) throw new Error('no Media Source Extensions');
      const mime = 'video/mp4; codecs="' + (this.codecs || 'avc1.640029') + '"';
      if (Source.isTypeSupported && !Source.isTypeSupported(mime)) throw new Error('this browser cannot play ' + mime);
      const source = new Source();
      if (Source === window.ManagedMediaSource) this.video.disableRemotePlayback = true;
      this.objectUrl = URL.createObjectURL(source);
      this.video.src = this.objectUrl;
      await new Promise(resolve => source.addEventListener('sourceopen', resolve, { once: true }));
      const buffer = source.addSourceBuffer(mime);
      this.buffer = buffer;
      this.append = data => new Promise((resolve, reject) => {
        const done = () => { buffer.removeEventListener('error', failed); resolve(); };
        const failed = () => { buffer.removeEventListener('updateend', done); reject(new Error('the browser refused a segment')); };
        buffer.addEventListener('updateend', done, { once: true });
        buffer.addEventListener('error', failed, { once: true });
        if (data === null) buffer.remove(this.removeFrom, this.removeTo);
        else buffer.appendBuffer(data);
      });
      const append = data => this.append(data);
      if (!playlist.init) throw new Error('the playlist names no init segment (fMP4 is needed)');
      await append(await fetchBytes(playlist.init, signal));
      // From the newest complete segment: as close to live as a segment.
      let next = playlist.segments.length ? playlist.segments[playlist.segments.length - 1].sequence : playlist.sequence;
      let first = true;
      const pump = async () => {
        for (;;) {
          for (const segment of playlist.segments) {
            if (segment.sequence < next) continue;
            await append(await fetchBytes(segment.uri, signal));
            next = segment.sequence + 1;
            this.segments++;
            await this.trim();
            this.toLive();
            if (first) { first = false; this.started(); }
          }
          if (playlist.ended) return;
          await sleep(Math.max(250, playlist.target * 400));
          playlist = parse(await fetchText(media, signal), media);
          if (next < playlist.sequence) next = playlist.sequence;
        }
      };
      const started = new Promise(resolve => { this.started = resolve; });
      pump().catch(error => { if (!signal.aborted) this.onFail(error); });
      this.video.play().catch(() => {});
      await started;
    }

    /** Back to the live edge when it fell more than two seconds behind. */
    toLive() {
      const ranges = this.buffer.buffered;
      if (!ranges.length) return;
      const end = ranges.end(ranges.length - 1);
      const start = ranges.start(ranges.length - 1);
      if (this.video.currentTime < start || end - this.video.currentTime > 2.5) this.video.currentTime = Math.max(start, end - 0.5);
    }

    /** Forgets what is more than 30 s behind. */
    async trim() {
      const ranges = this.buffer.buffered;
      if (!ranges.length || this.buffer.updating) return;
      const behind = this.video.currentTime - 30;
      if (behind > ranges.start(0)) {
        this.removeFrom = ranges.start(0);
        this.removeTo = behind;
        await this.append(null);
      }
    }

    stop() {
      this.abort.abort();
      if (this.objectUrl) {
        this.video.removeAttribute('src');
        this.video.load();
        URL.revokeObjectURL(this.objectUrl);
        this.objectUrl = null;
      }
    }
  }

  window.OXHls = { Reader, parse };
})();

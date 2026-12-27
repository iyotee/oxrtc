// The pure half of the recordings page: times, the timeline's geometry, the
// request of a `get`, the choice of a player. No DOM, so that
// `crates/api/tests/browser/recordings_parts.mjs` reads it with `node`.
'use strict';

(function (root) {
  const R = {};

  /** The longest `get` the page asks for in one request: an hour (the server cuts it to `playback.max_duration_seconds`). */
  R.MAX_REQUEST_MS = 3600000;
  /** The shortest view the timeline zooms to. */
  R.MIN_VIEW_MS = 10000;
  /** The longest clip the page lets a visitor download in one file. */
  R.MAX_CLIP_MS = 3600000;

  /**
   * An RFC 3339 time as milliseconds since 1970, NaN when it is not one.
   * Digits past the millisecond are dropped, as `Date` cannot hold them.
   */
  R.parseTime = function (text) {
    const m = /^(\d{4})-(\d\d)-(\d\d)[Tt ](\d\d):(\d\d):(\d\d)(?:[.,](\d+))?([Zz]|[+-]\d\d:?\d\d)$/.exec(String(text));
    if (!m) return NaN;
    const ms = m[7] ? Math.floor(Number('0.' + m[7]) * 1000 + 1e-9) : 0;
    let offset = 0;
    if (m[8] !== 'Z' && m[8] !== 'z') {
      const digits = m[8].replace(':', '');
      offset = (digits[0] === '-' ? -1 : 1) * (Number(digits.slice(1, 3)) * 60 + Number(digits.slice(3, 5))) * 60000;
    }
    const at = Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6], ms);
    // `Date.UTC` carries a month 13 into the next year: a time it moved is not the one written.
    const back = new Date(at);
    const same = back.getUTCMonth() === +m[2] - 1 && back.getUTCDate() === +m[3] && back.getUTCHours() === +m[4] && back.getUTCMinutes() === +m[5] && back.getUTCSeconds() === +m[6];
    return Number.isFinite(at) && same ? at - offset : NaN;
  };

  /** A time as the server reads it: RFC 3339, UTC, milliseconds. */
  R.isoTime = ms => new Date(Math.round(ms)).toISOString();

  /**
   * The spans of a `list` answer (`[{start, duration, url}]`) as `{start,
   * end}` in milliseconds, oldest first; an entry that is not a time and a
   * length is left out, and spans that overlap or touch become one.
   */
  R.spans = function (items) {
    const made = [];
    for (const item of Array.isArray(items) ? items : []) {
      const start = R.parseTime(item && item.start);
      const seconds = Number(item && item.duration);
      if (!Number.isFinite(start) || !Number.isFinite(seconds) || seconds < 0) continue;
      made.push({ start, end: start + Math.round(seconds * 1000) });
    }
    made.sort((a, b) => a.start - b.start);
    const merged = [];
    for (const span of made) {
      const last = merged[merged.length - 1];
      if (last && span.start <= last.end) last.end = Math.max(last.end, span.end);
      else merged.push({ start: span.start, end: span.end });
    }
    return merged;
  };

  /** The local day that holds `ms`: its first instant and the next day's (a day with a clock change is 23 or 25 hours). */
  R.dayOf = function (ms) {
    const d = new Date(ms);
    const start = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
    const end = new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1).getTime();
    return { start, end };
  };

  /** A day's `YYYY-MM-DD` as the local day it names, NaN for anything else. */
  R.dayStart = function (text) {
    const m = /^(\d{4})-(\d\d)-(\d\d)$/.exec(String(text));
    if (!m) return NaN;
    const at = new Date(+m[1], +m[2] - 1, +m[3]);
    return at.getMonth() === +m[2] - 1 ? at.getTime() : NaN;
  };

  /** The local `YYYY-MM-DD` of an instant. */
  R.dayText = function (ms) {
    const d = new Date(ms);
    const two = n => String(n).padStart(2, '0');
    return d.getFullYear() + '-' + two(d.getMonth() + 1) + '-' + two(d.getDate());
  };

  /** The first instant of the local day `days` after the one that holds `ms`. */
  R.addDays = function (ms, days) {
    const d = new Date(ms);
    return new Date(d.getFullYear(), d.getMonth(), d.getDate() + days).getTime();
  };

  /** A view, `{start, end}`, kept inside `bounds` and at least `MIN_VIEW_MS` long. */
  R.fit = function (view, bounds) {
    const room = bounds.end - bounds.start;
    let length = Math.min(Math.max(view.end - view.start, Math.min(R.MIN_VIEW_MS, room)), room);
    let start = Math.min(Math.max(view.start, bounds.start), bounds.end - length);
    return { start, end: start + length };
  };

  /** `view` zoomed by `factor` (under 1 is closer) around the instant `focus`, which keeps its place on the screen. */
  R.zoom = function (view, focus, factor, bounds) {
    const length = (view.end - view.start) * factor;
    const share = (focus - view.start) / (view.end - view.start);
    const start = focus - share * length;
    return R.fit({ start, end: start + length }, bounds);
  };

  /** `view` moved by `delta` milliseconds, kept inside `bounds`. */
  R.pan = (view, delta, bounds) => R.fit({ start: view.start + delta, end: view.end + delta }, bounds);

  /** The pixel of `t` on a timeline `width` wide showing `view`. */
  R.xOf = (view, width, t) => ((t - view.start) / (view.end - view.start)) * width;

  /** The instant under the pixel `x`. */
  R.timeAt = (view, width, x) => view.start + (x / width) * (view.end - view.start);

  /** The spans that show in `view`, each as `{x, w, start, end}` in pixels of a timeline `width` wide (at least one pixel wide, so that a short span is seen). */
  R.bars = function (spans, view, width) {
    const out = [];
    for (const span of spans) {
      if (span.end < view.start || span.start > view.end) continue;
      const x = Math.max(0, R.xOf(view, width, span.start));
      const right = Math.min(width, R.xOf(view, width, span.end));
      out.push({ x, w: Math.max(1, right - x), start: span.start, end: span.end });
    }
    return out;
  };

  /** What a tick of the axis is spaced by, in milliseconds. */
  const STEPS = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 43200].map(s => s * 1000);

  /** The marks of the axis: about one every `gap` pixels, on a round local time. */
  R.ticks = function (view, width, gap) {
    const wanted = ((view.end - view.start) * (gap || 80)) / Math.max(width, 1);
    const step = STEPS.find(s => s >= wanted) || STEPS[STEPS.length - 1];
    const zone = new Date(view.start).getTimezoneOffset() * 60000;
    const out = [];
    for (let t = Math.ceil((view.start - zone) / step) * step + zone; t <= view.end; t += step) {
      out.push({ t, label: R.clock(t, step < 60000), major: ((t - zone) % (step * 4)) === 0 });
    }
    return out;
  };

  /** A local `HH:MM`, or `HH:MM:SS` with `seconds`. */
  R.clock = function (ms, seconds) {
    const d = new Date(ms);
    const two = n => String(n).padStart(2, '0');
    return two(d.getHours()) + ':' + two(d.getMinutes()) + (seconds ? ':' + two(d.getSeconds()) : '');
  };

  /** A length of time for a person: `1 h 02 min`, `4 min 05 s`, `12 s`. */
  R.length = function (ms) {
    const total = Math.max(0, Math.round(ms / 1000));
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    const two = n => String(n).padStart(2, '0');
    if (h) return h + ' h ' + two(m) + ' min';
    if (m) return m + ' min ' + two(s) + ' s';
    return s + ' s';
  };

  /**
   * Where playing from `t` starts: `t` when a span holds it, else the start
   * of the next span, else null (there is nothing after `t`). `end` is where
   * that span stops.
   */
  R.playFrom = function (spans, t) {
    for (const span of spans) {
      if (t >= span.start && t < span.end) return { at: t, end: span.end };
      if (span.start > t) return { at: span.start, end: span.end };
    }
    return null;
  };

  /** The span after the one that holds `t`, or null. */
  R.after = (spans, t) => spans.find(span => span.start > t) || null;

  /**
   * A clip from two instants, in order, kept inside what is recorded and
   * `MAX_CLIP_MS` long; null when nothing is recorded between them.
   */
  R.clip = function (a, b, spans) {
    let start = Math.min(a, b);
    let end = Math.max(a, b);
    end = Math.min(end, start + R.MAX_CLIP_MS);
    const first = R.playFrom(spans, start);
    if (!first || first.at >= end) return null;
    return { start: first.at, end };
  };

  /** The length one `get` asks for from `at`: to the end of its span, at most `MAX_REQUEST_MS`. */
  R.requestLength = (at, end) => Math.min(Math.max(end - at, 0), R.MAX_REQUEST_MS);

  /** A query value, encoded; the server decodes it as it does any query. */
  const enc = encodeURIComponent;

  /** The query of a `list` for `stream` between two instants. */
  R.listQuery = (stream, from, to) =>
    'src=' + enc(stream) + '&start=' + enc(R.isoTime(from)) + '&end=' + enc(R.isoTime(to));

  /** The address of a `get`, relative to the page (so that a proxy's prefix holds). `filename` makes it a download. */
  R.getUrl = function (stream, start, ms, filename) {
    return 'api/recordings/get?src=' + enc(stream) + '&start=' + enc(R.isoTime(start)) +
      '&duration=' + (Math.max(ms, 1) / 1000).toFixed(3) + (filename ? '&filename=' + enc(filename) : '');
  };

  /** A file name for a clip: the stream's name kept to the letters a file system takes, the local start time, `.mp4`. */
  R.clipName = function (stream, start) {
    const d = new Date(start);
    const two = n => String(n).padStart(2, '0');
    const stamp = d.getFullYear() + two(d.getMonth() + 1) + two(d.getDate()) + '-' + two(d.getHours()) + two(d.getMinutes()) + two(d.getSeconds());
    const name = String(stream).replace(/[^A-Za-z0-9._-]+/g, '_').replace(/^[._]+|_+$/g, '').slice(0, 60) || 'stream';
    return name + '_' + stamp + '.mp4';
  };

  /**
   * The way this browser plays what the server sends: `fmp4` (a fragmented
   * MP4, played by a `<video>` as it arrives) when the browser plays H.264
   * in MP4, else null. `can` is `video.canPlayType`.
   */
  R.pickPlayer = function (can) {
    for (const type of ['video/mp4; codecs="avc1.640028"', 'video/mp4; codecs="avc1.42E01E"', 'video/mp4']) {
      if (can(type)) return 'fmp4';
    }
    return null;
  };

  /** The arrow key's step on a view: a twentieth of it, a fifth with shift, never under a second. */
  R.step = (view, shift) => Math.max(1000, Math.round((view.end - view.start) / (shift ? 5 : 20)));

  root.OXRec = R;
})(typeof window !== 'undefined' ? window : globalThis);

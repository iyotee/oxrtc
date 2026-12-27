// The recordings page's timeline: one SVG that shows a day (or a part of it)
// as a bar of what is recorded, with gaps left empty, the instant playing,
// the instant now, and a clip with two handles. It draws and reports what the
// visitor asks (a click, a drag, a key, the wheel); the page decides what to do.
'use strict';

(function () {
  const { el } = OX;
  const R = OXRec;
  const HEIGHT = 88;
  const AXIS = 22;
  /** A pointer that moves less than this many pixels between press and release clicked. */
  const DRAG_PIXELS = 5;

  /**
   * `on`: `seek(t)` plays from `t`; `cursor(t)` the cursor moved by a key (no
   * play yet); `clip(a, b)` the clip is `a` to `b`; `view()` the view moved.
   */
  function create(on) {
    const svg = el('svg:svg', { class: 'timeline', role: 'application', tabindex: 0, height: HEIGHT, preserveAspectRatio: 'none',
      'aria-label': 'Timeline of what is recorded. Left and right arrows move the cursor, Enter plays from it, plus and minus zoom, page up and page down move the view.' });
    let bounds = { start: 0, end: 86400000 };
    let view = bounds;
    let spans = [];
    let now = null;
    let cursor = null;
    let clip = null;
    let width = 800;
    let empty = '';
    const layers = {};
    for (const name of ['back', 'axis', 'spans', 'clip', 'now', 'cursor', 'handles']) {
      layers[name] = el('svg:g', { class: name });
      svg.append(layers[name]);
    }

    const x = t => R.xOf(view, width, t);
    const at = event => R.timeAt(view, width, event.clientX - svg.getBoundingClientRect().left);

    function drawAxis() {
      const marks = [];
      for (const tick of R.ticks(view, width, 90)) {
        marks.push(el('svg:line', { class: 'tick' + (tick.major ? ' major' : ''), x1: x(tick.t), x2: x(tick.t), y1: 0, y2: HEIGHT - AXIS + 4 }));
        marks.push(el('svg:text', { class: 'tick-label', x: x(tick.t) + 3, y: HEIGHT - 6, text: tick.label }));
      }
      layers.axis.replaceChildren(...marks);
    }

    function drawSpans() {
      const bars = R.bars(spans, view, width).map(bar => el('svg:rect', { class: 'span' + (now !== null && bar.end >= now - 2000 ? ' open' : ''),
        x: bar.x, y: 8, width: bar.w, height: HEIGHT - AXIS - 12, rx: 2 }, el('svg:title', { text: R.clock(bar.start, true) + ' to ' + R.clock(bar.end, true) + ', ' + R.length(bar.end - bar.start) })));
      if (!bars.length && empty) bars.push(el('svg:text', { class: 'rec-empty', x: width / 2, y: (HEIGHT - AXIS) / 2 + 4, text: empty }));
      layers.spans.replaceChildren(...bars);
    }

    function drawNow() {
      const inside = now !== null && now >= view.start && now <= view.end;
      layers.now.replaceChildren(...(inside ? [
        el('svg:line', { class: 'now', x1: x(now), x2: x(now), y1: 0, y2: HEIGHT - AXIS + 4 }),
        el('svg:text', { class: 'now-label', x: Math.min(x(now) + 4, width - 28), y: 12, text: 'now' })] : []));
    }

    function drawCursor() {
      const inside = cursor !== null && cursor >= view.start && cursor <= view.end;
      layers.cursor.replaceChildren(...(inside ? [el('svg:line', { class: 'cursor', x1: x(cursor), x2: x(cursor), y1: 0, y2: HEIGHT - AXIS + 4 })] : []));
    }

    /**
     * A handle, made once (a redraw that replaced it would end the drag that
     * holds the pointer). `where()` is the instant it stands at; a drag or the
     * arrow keys call `move(t)`.
     */
    function handle(label, where, move) {
      const node = el('svg:rect', { class: 'handle', role: 'slider', tabindex: 0, y: 2, width: 8, height: HEIGHT - AXIS + 4, rx: 3, 'aria-label': label });
      node.addEventListener('keydown', event => {
        const delta = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
        if (!delta) return;
        event.preventDefault();
        event.stopPropagation();
        move(where() + delta * (event.shiftKey ? 10000 : 1000));
      });
      node.addEventListener('pointerdown', event => {
        event.stopPropagation();
        node.setPointerCapture(event.pointerId);
        const drag = e => move(at(e));
        node.addEventListener('pointermove', drag);
        node.addEventListener('pointerup', () => node.removeEventListener('pointermove', drag), { once: true });
      });
      return node;
    }
    const startHandle = handle('Clip start', () => clip.start, t => on.clip(Math.min(t, clip.end - 1000), clip.end));
    const endHandle = handle('Clip end', () => clip.end, t => on.clip(clip.start, Math.max(t, clip.start + 1000)));
    layers.handles.append(startHandle, endHandle);

    function place(node, t) {
      node.setAttribute('x', x(t) - 4);
      node.setAttribute('aria-valuemin', Math.round(view.start / 1000));
      node.setAttribute('aria-valuemax', Math.round(view.end / 1000));
      node.setAttribute('aria-valuenow', Math.round(t / 1000));
      node.setAttribute('aria-valuetext', R.clock(t, true));
    }

    function drawClip() {
      layers.handles.setAttribute('display', clip ? 'inline' : 'none');
      if (!clip) {
        layers.clip.replaceChildren();
        return;
      }
      layers.clip.replaceChildren(el('svg:rect', { class: 'clip', x: x(clip.start), y: 0, width: Math.max(1, x(clip.end) - x(clip.start)), height: HEIGHT - AXIS + 4 }));
      place(startHandle, clip.start);
      place(endHandle, clip.end);
    }

    function draw() {
      width = Math.max(200, Math.round(svg.getBoundingClientRect().width) || width);
      svg.setAttribute('viewBox', '0 0 ' + width + ' ' + HEIGHT);
      layers.back.replaceChildren(el('svg:rect', { class: 'back', x: 0, y: 0, width, height: HEIGHT - AXIS + 4 }));
      drawAxis();
      drawSpans();
      drawClip();
      drawNow();
      drawCursor();
    }

    function setView(next) {
      view = R.fit(next, bounds);
      draw();
      on.view();
    }

    /** Moves the view so that `t` shows, keeping its length. */
    function reveal(t) {
      if (t < view.start || t > view.end) setView({ start: t - (view.end - view.start) / 2, end: t + (view.end - view.start) / 2 });
    }

    svg.addEventListener('wheel', event => {
      event.preventDefault();
      if (event.shiftKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) {
        const move = (event.deltaX || event.deltaY) > 0 ? 1 : -1;
        setView(R.pan(view, move * R.step(view, false), bounds));
      } else {
        setView(R.zoom(view, at(event), event.deltaY > 0 ? 1.25 : 0.8, bounds));
      }
    }, { passive: false });

    svg.addEventListener('pointerdown', event => {
      if (event.button !== 0) return;
      svg.focus();
      const from = at(event);
      const startX = event.clientX;
      let dragged = false;
      svg.setPointerCapture(event.pointerId);
      const move = e => {
        if (!dragged && Math.abs(e.clientX - startX) < DRAG_PIXELS) return;
        dragged = true;
        on.clip(from, at(e));
      };
      const up = e => {
        svg.removeEventListener('pointermove', move);
        if (!dragged) on.seek(from);
        e.stopPropagation();
      };
      svg.addEventListener('pointermove', move);
      svg.addEventListener('pointerup', up, { once: true });
      svg.addEventListener('pointercancel', () => svg.removeEventListener('pointermove', move), { once: true });
    });

    svg.addEventListener('keydown', event => {
      const there = cursor === null ? view.start : cursor;
      switch (event.key) {
        case 'ArrowLeft': case 'ArrowRight': {
          const t = Math.min(Math.max(there + (event.key === 'ArrowLeft' ? -1 : 1) * R.step(view, event.shiftKey), bounds.start), bounds.end);
          on.cursor(t);
          reveal(t);
          break;
        }
        case 'Enter': case ' ': on.seek(there); break;
        case '+': case '=': setView(R.zoom(view, there, 0.5, bounds)); break;
        case '-': case '_': setView(R.zoom(view, there, 2, bounds)); break;
        case '0': setView(bounds); break;
        case 'PageUp': setView(R.pan(view, -(view.end - view.start), bounds)); break;
        case 'PageDown': setView(R.pan(view, view.end - view.start, bounds)); break;
        case 'Home': if (spans.length) { on.cursor(spans[0].start); reveal(spans[0].start); } break;
        case 'End': if (spans.length) { const last = spans[spans.length - 1].end - 1000; on.cursor(last); reveal(last); } break;
        default: return;
      }
      event.preventDefault();
    });

    if (typeof ResizeObserver === 'function') new ResizeObserver(() => draw()).observe(svg);

    return {
      node: svg,
      draw,
      /** What the day is: the most the view may show. The view shows all of it. */
      setBounds(next) { bounds = next; view = next; draw(); },
      view: () => view,
      setView,
      zoom(factor) { setView(R.zoom(view, cursor !== null && cursor >= view.start && cursor <= view.end ? cursor : (view.start + view.end) / 2, factor, bounds)); },
      pan(direction) { setView(R.pan(view, direction * (view.end - view.start) / 2, bounds)); },
      reset() { setView(bounds); },
      setSpans(next, message) { spans = next; empty = message || ''; drawSpans(); drawNow(); },
      setNow(t) { now = t; drawNow(); },
      setCursor(t) { cursor = t; drawCursor(); },
      setClip(next) { clip = next; drawClip(); },
      reveal,
    };
  }

  window.OXRecTimeline = { create };
})();

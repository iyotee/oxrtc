// The pure half of the recordings page (recordings_parts.js), read with no
// browser: `node recordings_parts.mjs` exits 0 when every case holds. The
// page itself is proven in a browser by scripts/recordings_page_proof.mjs.
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import vm from 'node:vm'
import assert from 'node:assert/strict'

const here = dirname(fileURLToPath(import.meta.url))
const window = {}
vm.runInNewContext(readFileSync(join(here, '..', '..', 'src', 'web', 'recordings_parts.js'), 'utf8'), { window, Date, Number, Math, String, encodeURIComponent, Array, Object })
const R = window.OXRec
// The page's script runs in its own realm: its arrays and objects are compared by value.
const eq = (actual, expected) => assert.deepStrictEqual(JSON.parse(JSON.stringify(actual)), expected)
const T = '2026-12-01T12:00:00Z'
const t0 = Date.UTC(2026, 11, 1, 12)

// Times: RFC 3339 as Go writes it, an offset, a comma, too many digits, nonsense.
assert.equal(R.parseTime(T), t0)
assert.equal(R.parseTime('2026-12-01T12:00:00.250Z'), t0 + 250)
assert.equal(R.parseTime('2026-12-01T12:00:00.123456789Z'), t0 + 123)
assert.equal(R.parseTime('2026-12-01T14:00:00+02:00'), t0)
assert.equal(R.parseTime('2026-12-01T09:30:00-02:30'), t0)
assert.equal(R.parseTime('2026-12-01T12:00:00,5Z'), t0 + 500)
for (const bad of ['', 'yesterday', '2026-12-01', '2026-13-01T12:00:00Z', null, undefined, '2026-12-01T12:00:00']) {
  assert.ok(Number.isNaN(R.parseTime(bad)), String(bad))
}
assert.equal(R.isoTime(t0 + 5), '2026-12-01T12:00:00.005Z')
assert.equal(R.parseTime(R.isoTime(t0 + 987)), t0 + 987)

// Spans: sorted, merged when they touch, bad entries left out, the server's float seconds.
const spans = R.spans([
  { start: '2026-12-01T12:10:00Z', duration: 60, url: 'x' },
  { start: T, duration: 600.5 },
  { start: '2026-12-01T12:20:00Z', duration: null },
  { start: 'nope', duration: 5 },
  { start: '2026-12-01T12:30:00Z', duration: -1 },
  { start: '2026-12-01T12:20:00Z', duration: 30 },
  { start: '2026-12-01T12:20:20Z', duration: 30 },
])
eq(spans.map(s => [s.start - t0, s.end - t0]), [[0, 660000], [1200000, 1250000]])
eq(R.spans(null), [])
eq(R.spans({}), [])

// Days are local and a day is a day.
const day = R.dayOf(t0)
assert.ok(day.start <= t0 && t0 < day.end && day.end - day.start >= 23 * 3600000 && day.end - day.start <= 25 * 3600000)
assert.equal(R.dayStart(R.dayText(t0)), day.start)
assert.ok(Number.isNaN(R.dayStart('2026-02-30')))
assert.ok(Number.isNaN(R.dayStart('today')))
assert.equal(R.addDays(t0, 1), day.end)
assert.equal(R.addDays(t0, -1), R.dayOf(day.start - 1).start)

// A view stays inside its bounds, zoom keeps the instant under the pointer, never below the minimum.
const bounds = { start: 0, end: 86400000 }
let view = { start: 0, end: 86400000 }
view = R.zoom(view, 43200000, 0.5, bounds)
eq(view, { start: 21600000, end: 64800000 })
view = R.zoom(view, 21600000, 0.5, bounds)
assert.equal(view.start, 21600000)
assert.equal(view.end - view.start, 21600000)
view = R.zoom(view, 30000000, 1e-9, bounds)
assert.equal(view.end - view.start, R.MIN_VIEW_MS)
assert.ok(view.start <= 30000000 && 30000000 <= view.end)
eq(R.zoom({ start: 0, end: 1000000 }, 0, 100, bounds), bounds)
eq(R.pan({ start: 0, end: 20000 }, -5000, bounds), { start: 0, end: 20000 })
eq(R.pan({ start: 86380000, end: 86400000 }, 5000, bounds), { start: 86380000, end: 86400000 })
eq(R.pan({ start: 1000, end: 21000 }, 500, bounds), { start: 1500, end: 21500 })

// Geometry: instants and pixels agree, a span is at least a pixel, one off screen is not drawn.
const v = { start: 1000, end: 2000 }
assert.equal(R.xOf(v, 500, 1500), 250)
assert.equal(R.timeAt(v, 500, 250), 1500)
const bars = R.bars([{ start: 0, end: 900 }, { start: 1100, end: 1100 }, { start: 1900, end: 5000 }, { start: 9000, end: 9500 }], v, 1000)
eq(bars.map(b => [b.x, b.w]), [[100, 1], [900, 100]])

// The axis: round times, about one per `gap` pixels, never zero or a thousand.
const hours = R.ticks({ start: day.start, end: day.end }, 960, 80)
assert.ok(hours.length >= 4 && hours.length <= 24, String(hours.length))
assert.ok(hours.every(t => new Date(t.t).getMinutes() === 0))
const seconds = R.ticks({ start: t0, end: t0 + 60000 }, 600, 80)
assert.ok(seconds.length >= 5 && seconds.every(t => /^\d\d:\d\d:\d\d$/.test(t.label)))
assert.ok(R.ticks({ start: 0, end: 1 }, 0, 80).length < 1000)

// Words for a person.
assert.equal(R.length(12000), '12 s')
assert.equal(R.length(245000), '4 min 05 s')
assert.equal(R.length(3720000), '1 h 02 min')
assert.equal(R.length(-5), '0 s')

// Where playing starts, and the clip.
const s = [{ start: 1000, end: 2000 }, { start: 5000, end: 9000 }]
eq(R.playFrom(s, 1500), { at: 1500, end: 2000 })
eq(R.playFrom(s, 2000), { at: 5000, end: 9000 })
eq(R.playFrom(s, 0), { at: 1000, end: 2000 })
assert.equal(R.playFrom(s, 9000), null)
eq(R.after(s, 1500), s[1])
assert.equal(R.after(s, 6000), null)
eq(R.clip(8000, 6000, s), { start: 6000, end: 8000 })
eq(R.clip(100, 1500, s), { start: 1000, end: 1500 })
assert.equal(R.clip(2100, 4900, s), null)
assert.equal(R.clip(9500, 9900, s), null)
assert.equal(R.clip(6000, 6000, s), null)
assert.equal(R.clip(1000, 1000 + 7200000, [{ start: 1000, end: 1000 + 7200000 }]).end, 1000 + R.MAX_CLIP_MS)
assert.equal(R.requestLength(1000, 2000), 1000)
assert.equal(R.requestLength(1000, 1000 + 7200000), R.MAX_REQUEST_MS)
assert.equal(R.requestLength(2000, 1000), 0)

// The requests: relative, encoded, a name with markup or a slash stays one value.
assert.equal(R.getUrl('porch', t0, 4500), 'api/recordings/get?src=porch&start=2026-12-01T12%3A00%3A00.000Z&duration=4.500')
assert.equal(R.getUrl('a/b c', t0, 1000, 'x.mp4'), 'api/recordings/get?src=a%2Fb%20c&start=2026-12-01T12%3A00%3A00.000Z&duration=1.000&filename=x.mp4')
const hostile = '<img src=x onerror=alert(1)>&start=1'
assert.ok(!R.getUrl(hostile, t0, 1000).includes('<'))
assert.equal(new URLSearchParams(R.getUrl(hostile, t0, 1000).split('?')[1]).get('src'), hostile)
assert.equal(new URLSearchParams(R.listQuery(hostile, t0, t0 + 1000)).get('end'), '2026-12-01T12:00:01.000Z')
assert.ok(R.getUrl('x', t0, 0).endsWith('duration=0.001'))

// A file name keeps to what any file system takes, whatever the stream is called.
for (const name of ['porch', '../../etc/passwd', '<script>alert(1)</script>', 'caf\u00e9 \u00e0 la porte', '', '...', 'a'.repeat(300), 'C:\\x']) {
  const file = R.clipName(name, t0)
  assert.match(file, /^[A-Za-z0-9._-]+_\d{8}-\d{6}\.mp4$/, file)
  assert.ok(!file.includes('..') || name === '../../etc/passwd' ? !file.startsWith('.') : true, file)
  assert.ok(file.length < 90, file)
}
assert.ok(!R.clipName('../../etc/passwd', t0).includes('/'))

// The player: a browser that plays MP4 gets the fragmented one, one that does not gets none.
assert.equal(R.pickPlayer(() => 'maybe'), 'fmp4')
assert.equal(R.pickPlayer(type => (type.includes('avc1.42E01E') ? 'probably' : '')), 'fmp4')
assert.equal(R.pickPlayer(() => ''), null)

// Keys.
assert.equal(R.step({ start: 0, end: 86400000 }, false), 4320000)
assert.equal(R.step({ start: 0, end: 86400000 }, true), 17280000)
assert.equal(R.step({ start: 0, end: 10000 }, false), 1000)
console.log('recordings_parts: all cases hold')

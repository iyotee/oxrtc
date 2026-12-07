// Media-page probe: hls.js, dash.js, go2rtc's own player (MSE) and a <video src> in headless Edge
// (or Firefox) play a server's output, and the picture shown is read against the camera's clock.
//
// Usage: node hls_probe.mjs <job.json> <out.json>
//
// job.json: { channel, libs?, www?, plays: [ { name, kind, wave, pre_ms, seconds, warmup_ms, url|page,
//             upstream, auth, e0, frame_ms, width, hls?, dash?, decode } ], raw? }
//   kind     hls (hls.js 1.7.4, lowLatencyMode) | dash (dash.js 5.3.0) | mp4 (<video src=url>) |
//            player (go2rtc's own page, www/<page>, MSE over /api/ws)
//   url      the media URL, a path on the upstream server ("/api/stream.m3u8?src=cam&mp4"); for kind
//            player, "page" is the page's path ("/stream.html?src=cam&mode=mse")
//   upstream the server under test, "http://127.0.0.1:port"; every request of the page goes through a
//            local proxy to it (same origin, so a canvas may read the picture, and the credential in
//            "auth" - an Authorization header value - is added by the proxy, as Home Assistant's ingress
//            does). Plays of one wave run at the same time, waves one after the other; "pre_ms" waits
//            first (a cold cycle's gap).
//   e0, frame_ms, width   the camera's clock (cams/publisher.calibrate) and the width the code was burnt
//            at; without e0 only the first picture is timed.
// out.json: { ua, channel, plays: [ { name, first_picture_ms, first_frame_cb_ms, latency_ms {mean,p50,p95,
//            min,n}, frames, dropped, played_s, over_s, size, audio_bytes, errors, behind_s } ] }
//
// Never a request leaves the page for anything but the proxy; hls.js and dash.js come from
// OXRTC_PLAYER_LIBS (bench/clients/node_modules, npm install in bench/clients).
import { createRequire } from 'node:module'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { playwrightFrom } from './playwright_from.mjs'
import { serve } from './page_server.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const from = playwrightFrom(here)
const require = createRequire(from)
const pw = require('playwright')
const [jobPath, outPath] = process.argv.slice(2)
const job = JSON.parse(readFileSync(jobPath, 'utf8'))
const libs = process.env.OXRTC_PLAYER_LIBS || job.libs || join(here, 'node_modules')
const www = process.env.OXRTC_GO2RTC_WWW || job.www || join(here, '..', '..', '..', 'refs', 'go2rtc', 'www')
const lib = {
  '/__hls.js': join(libs, 'hls.js/dist/hls.min.js'),
  '/__dash.js': join(libs, 'dashjs/dist/modern/umd/dash.all.min.js'),
  '/__framecode.js': join(here, 'framecode.js'),
}

const PAGE = '<!doctype html><html><body style="margin:0"><video id=v muted autoplay playsinline width=640></video>' +
  '<script src="/__hls.js"></script><script src="/__dash.js"></script><script src="/__framecode.js"></script><script>' +
  'window.errors=[];window.t0=0;window.firstCb=null;' +
  'window.startPlay=(url,kind)=>{const v=document.getElementById("v");window.t0=Date.now();' +
  'if(v.requestVideoFrameCallback){v.requestVideoFrameCallback(()=>{if(window.firstCb===null)window.firstCb=Date.now()-window.t0})}' +
  'if(kind==="dash"){const p=dashjs.MediaPlayer().create();p.initialize(v,url,true);window.dp=p;p.on("error",e=>errors.push(String(e.error&&e.error.message||e.error)))}' +
  'else if(kind==="mp4"){v.src=url;v.play().catch(e=>errors.push(String(e)))}' +
  'else{const h=new Hls({lowLatencyMode:true});h.on(Hls.Events.ERROR,(_,d)=>{if(d.fatal)errors.push(d.details)});h.loadSource(url);h.attachMedia(v);window.hls=h}}' +
  '</script></body></html>'

// Reads the first <video> of the page (a page of go2rtc's own has one made by its player).
const sampler = () => {
  window.errors = window.errors || []
  window.sample = (ref) => {
    const v = document.querySelector('video')
    if (!v || !v.videoWidth) return { code: -1, now: Date.now(), t: v ? v.currentTime : 0 }
    const c = window.__c || (window.__c = document.createElement('canvas'))
    const b = benchFrameCode.bandSize(v.videoWidth, ref)
    c.width = b.width; c.height = b.height
    const x = c.getContext('2d', { willReadFrequently: true })
    x.drawImage(v, 0, 0, b.width, b.height, 0, 0, b.width, b.height)
    const q = v.getVideoPlaybackQuality()
    if (!q.totalVideoFrames) return { code: -1, now: Date.now(), t: v.currentTime }  // sized, nothing decoded yet: a black picture reads as code 0
    const end = v.buffered.length ? v.buffered.end(v.buffered.length - 1) : null
    return { code: benchFrameCode.decodeRgba(x.getImageData(0, 0, b.width, b.height).data, b.width, v.videoWidth, ref),
      now: Date.now(), t: v.currentTime, w: v.videoWidth, h: v.videoHeight, frames: q.totalVideoFrames,
      dropped: q.droppedVideoFrames, audio: v.webkitAudioDecodedByteCount || 0, end,
      // Firefox counts no decoded sound bytes: whether the element has a sound track is what it says instead.
      sound_track: v.mozHasAudio === undefined ? null : v.mozHasAudio }
  }
}

let realUa = null
const period = (spec) => 4096 * spec.frame_ms
const wrap = (d, p) => { let x = ((d % p) + p) % p; if (x > p / 2) x -= p; return x }
const pct = (a, q) => a.length ? Math.round(a[Math.min(a.length - 1, Math.floor(q * (a.length - 1)))]) : null

async function play(browser, spec) {
  const server = await serve(spec, { lib, www: spec.kind === 'player' ? www : null, pages: { '/__probe__.html': PAGE } })
  const origin = 'http://127.0.0.1:' + server.address().port
  // A headless Chromium names itself "HeadlessChrome/n", which go2rtc's Safari test (" Safari/" without " Chrome/")
  // takes for Safari and answers stream.mp4 with a redirect to HLS, which Edge cannot play: the probe presents
  // the UA of the same browser headed, as a person's browser sends it.
  const ctx = await browser.newContext(realUa ? { userAgent: realUa } : {})
  const tab = await ctx.newPage()
  const out = { name: spec.name, kind: spec.kind, started_ms: Date.now() }
  try {
    const consoleErrors = []
    tab.on('pageerror', e => consoleErrors.push(String(e).slice(0, 200)))
    let started
    if (spec.kind === 'player') {
      await tab.goto(origin + spec.page, { waitUntil: 'commit' })
      started = Date.now()
    } else {
      await tab.goto(origin + '/__probe__.html')
      started = Date.now()
      await tab.evaluate(([u, k]) => window.startPlay(u, k), [origin + spec.url, spec.kind])
    }
    if (spec.kind === 'player') await tab.addScriptTag({ path: lib['/__framecode.js'] })
    await tab.evaluate(sampler)
    const samples = []
    let firstAt = null
    while (Date.now() - started < spec.seconds * 1000) {
      await tab.waitForTimeout(100)
      const s = await tab.evaluate(r => window.sample(r), spec.width)
      samples.push(s)
      if (firstAt === null && s.code >= 0) firstAt = s.now
      if (spec.hold_ms != null && firstAt !== null && s.now - firstAt >= spec.hold_ms) break
    }
    const errors = (await tab.evaluate(() => window.errors)).concat(consoleErrors)
    const firstCb = spec.kind === 'player' ? null : await tab.evaluate(() => window.firstCb)
    const warm = spec.warmup_ms ?? 8000
    const late = samples.filter(s => s.now - started > warm && s.code >= 0)
    const first = samples.find(s => s.code >= 0)
    const last = samples[samples.length - 1] || {}
    const lat = spec.e0 == null ? [] : late.map(s => wrap(s.now - (spec.e0 + s.code * spec.frame_ms), period(spec))).sort((a, b) => a - b)
    const adv = late.length > 1 ? +(late[late.length - 1].t - late[0].t).toFixed(2) : 0
    const wall = late.length > 1 ? +((late[late.length - 1].now - late[0].now) / 1000).toFixed(2) : 0
    const behind = late.length ? late.map(s => (s.end != null ? s.end - s.t : null)).filter(x => x != null) : []
    Object.assign(out, {
      first_picture_ms: first ? first.now - started : null,
      first_frame_cb_ms: firstCb,
      latency_ms: { mean: lat.length ? Math.round(lat.reduce((a, b) => a + b, 0) / lat.length) : null, p50: pct(lat, 0.5), p95: pct(lat, 0.95), min: pct(lat, 0), n: lat.length },
      frames: last.frames ?? 0, dropped: last.dropped ?? 0, played_s: adv, over_s: wall,
      size: last.w ? last.w + 'x' + last.h : null,
      audio_bytes: (last.audio || 0) - ((late[0] && late[0].audio) || 0), audio_total: last.audio || 0,
      sound_track: last.sound_track ?? null,
      behind_s: behind.length ? +(behind.reduce((a, b) => a + b, 0) / behind.length).toFixed(3) : null,
      errors,
    })
    if (job.raw) out.samples = samples.map(s => [s.now - started, s.code, +(s.t || 0).toFixed(3), s.frames || 0, s.dropped || 0])
  } catch (e) { out.failed = String(e).slice(0, 300) }
  out.ended_ms = Date.now()
  await ctx.close().catch(() => {})
  server.close()
  return out
}

const result = { plays: [], channel: job.channel }
let browser
try {
  const type = job.channel === 'firefox' ? pw.firefox : pw.chromium
  // Firefox plays media with no gesture by its own preferences, as in whep_probe.mjs.
  browser = await type.launch(job.channel === 'firefox'
    ? { headless: true, firefoxUserPrefs: { 'media.autoplay.default': 0, 'media.autoplay.blocking_policy': 0 } }
    : { channel: job.channel || 'msedge', headless: true })
  result.ua = await (async () => { const c = await browser.newContext(); const p = await c.newPage(); const ua = await p.evaluate(() => navigator.userAgent); await c.close(); return ua })()
  if (result.ua.includes('HeadlessChrome/')) realUa = result.ua.replace('HeadlessChrome/', 'Chrome/')
  const waves = new Map()
  for (const p of job.plays) { if (!waves.has(p.wave ?? 0)) waves.set(p.wave ?? 0, []); waves.get(p.wave ?? 0).push(p) }
  for (const wave of [...waves.keys()].sort((a, b) => a - b)) {
    const got = await Promise.all(waves.get(wave).map(async p => { if (p.pre_ms) await new Promise(r => setTimeout(r, p.pre_ms)); return play(browser, p) }))
    result.plays.push(...got)
  }
} catch (e) {
  result.error = String(e).slice(0, 500)
} finally {
  if (browser) await browser.close().catch(() => {})
}
writeFileSync(outPath, JSON.stringify(result))
process.exit(0)

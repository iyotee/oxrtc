// Codec-matrix browser probe (F30 MPG1): what headless Edge gets from a server for a stream, per delivery path.
//
// Usage: node codec_probe.mjs <job.json> <out.json>
//
// job.json: { channel?, support?: true, plays: [ { name, kind, upstream, path, seconds, mse? } ] }
//   kind  whep   WebRTC, a recvonly video + audio offer POSTed (non-trickle) to `path` (WHEP)
//         mse    go2rtc's WebSocket MSE dialect at `path` (/api/ws?src=): the page sends the codec list
//                `mse` ("std": go2rtc's own player list filtered by isTypeSupported, "all": none named)
//         hls    hls.js 1.7.4 on `path` (lowLatencyMode off: the plain player)
//         mp4    <video src=path> (stream.mp4)
//   upstream  "http://127.0.0.1:port", every request of the page goes through a local proxy to it
// out.json: { ua, support?: {...}, plays: [ { name, kind, first_picture_ms, first_audio_ms, frames, size,
//             audio_bytes, played_s, errors, tracks, answer, mime, hls, stats } ] }
//
// Never a request leaves the page for anything but the proxy; hls.js comes from OXRTC_PLAYER_LIBS
// (bench/clients/node_modules, npm install in bench/clients).
import { createRequire } from 'node:module'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { playwrightFrom } from './playwright_from.mjs'
import { serve } from './page_server.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const require = createRequire(playwrightFrom(here))
const pw = require('playwright')
const [jobPath, outPath] = process.argv.slice(2)
const job = JSON.parse(readFileSync(jobPath, 'utf8'))
const libs = process.env.OXRTC_PLAYER_LIBS || join(here, 'node_modules')
const lib = { '/__hls.js': join(libs, 'hls.js/dist/hls.min.js') }

// go2rtc's own player offers these (www/video-rtc.js CODECS); the probe sends the ones the browser supports.
const STANDARD = ['avc1.640029', 'avc1.64002A', 'avc1.640033', 'hvc1.1.6.L153.B0', 'mp4a.40.2', 'mp4a.40.5', 'flac', 'opus']
const SUPPORT = {
  mse: ['audio/mp4; codecs="mp3"', 'audio/mp4; codecs="mp4a.6B"', 'audio/mp4; codecs="mp4a.69"', 'audio/mp4; codecs="mp4a.40.2"',
    'audio/mp4; codecs="ac-3"', 'audio/mp4; codecs="ec-3"', 'audio/mp4; codecs="mp4a.A5"', 'audio/mp4; codecs="mp4a.A6"',
    'audio/mp4; codecs="opus"', 'audio/mp4; codecs="flac"', 'audio/mpeg', 'video/mp4; codecs="mp4v.20.9"', 'video/mp4; codecs="mp4v.61"',
    'video/mp4; codecs="mp4v.6A"', 'video/mp4; codecs="mp4v.20.240"', 'video/mp4; codecs="avc1.640029"', 'video/mp4; codecs="hvc1.1.6.L153.B0"',
    'video/mp4; codecs="vp09.00.10.08"', 'video/mp4; codecs="av01.0.04M.08"', 'video/mp2t; codecs="avc1.640029,mp4a.40.2"', 'video/mp2t',
    'video/mpeg', 'audio/mp2t'],
  canPlay: ['audio/mpeg', 'audio/mp4; codecs="mp3"', 'audio/mp4; codecs="ac-3"', 'audio/ac3', 'audio/mpeg; codecs="mp2"', 'audio/mp2',
    'video/mp4; codecs="mp4v.20.9"', 'video/mpeg', 'video/mp2t'],
  webcodecs: [['video', 'mp4v.20.9'], ['video', 'mp4v.61'], ['video', 'mp4v.6A'], ['audio', 'mp3'], ['audio', 'mp4a.6B'],
    ['audio', 'mp4a.69'], ['audio', 'ac-3'], ['audio', 'ec-3'], ['audio', 'mp4a.40.2'], ['audio', 'opus']],
}

const PAGE = `<!doctype html><html><body style="margin:0"><video id=v muted autoplay playsinline width=320></video>
<script src="/__hls.js"></script><script>
const STANDARD = ${JSON.stringify(STANDARD)}
const S = window.S = { errors: [], tracks: [], t0: 0 }
const v = document.getElementById('v')
const fail = e => S.errors.push(String(e && e.message || e).slice(0, 220))
v.addEventListener('error', () => S.errors.push('video element: ' + (v.error ? v.error.code + ' ' + v.error.message : '?')))
window.sample = () => {
  const q = v.getVideoPlaybackQuality ? v.getVideoPlaybackQuality() : {}
  return { now: Date.now(), t: v.currentTime, w: v.videoWidth, h: v.videoHeight, frames: q.totalVideoFrames || 0,
    audio: v.webkitAudioDecodedByteCount || 0, ready: v.readyState }
}
window.startPlay = async (kind, url, mse) => {
  S.t0 = Date.now()
  try {
    if (kind === 'mp4') { v.src = url; v.play().catch(fail) }
    else if (kind === 'hls') {
      if (!window.Hls || !Hls.isSupported()) return fail('hls.js unsupported')
      const h = new Hls({ lowLatencyMode: false }); S.hls = { levels: [], events: [] }
      h.on(Hls.Events.MANIFEST_PARSED, (_, d) => { S.hls.levels = d.levels.map(l => ({ video: l.videoCodec || null, audio: l.audioCodec || null, codecs: l.attrs && l.attrs.CODECS || null })) })
      h.on(Hls.Events.ERROR, (_, d) => { S.hls.events.push((d.fatal ? 'fatal ' : '') + d.type + '/' + d.details + (d.reason ? ' ' + String(d.reason).slice(0, 80) : '')) ; if (d.fatal) fail(d.details) })
      h.loadSource(url); h.attachMedia(v)
    } else if (kind === 'mse') await mseLoop(url, mse)
    else if (kind === 'whep') await whep(url)
  } catch (e) { fail(e) }
}
async function mseLoop(url, mode) {
  const list = mode === 'all' ? '' : STANDARD.filter(c => MediaSource.isTypeSupported('video/mp4; codecs="' + c + '"')).join()
  S.mseSent = list
  const ws = new WebSocket('ws://' + location.host + url); ws.binaryType = 'arraybuffer'
  const ms = new MediaSource(); v.src = URL.createObjectURL(ms)
  let sb = null; const queue = []
  const pump = () => { if (sb && !sb.updating && queue.length) { try { sb.appendBuffer(queue.shift()) } catch (e) { fail(e) } } }
  ws.onopen = () => ws.send(JSON.stringify({ type: 'mse', value: list }))
  ws.onerror = () => fail('websocket error')
  ws.onclose = e => { S.wsClosed = e.code }
  ws.onmessage = e => {
    if (typeof e.data === 'string') {
      const m = JSON.parse(e.data)
      if (m.type === 'mse') {
        S.mime = m.value
        if (!MediaSource.isTypeSupported(m.value)) return fail('MediaSource.isTypeSupported false: ' + m.value)
        const open = () => { try { sb = ms.addSourceBuffer(m.value); sb.mode = 'segments'; sb.addEventListener('updateend', pump); sb.addEventListener('error', () => fail('sourcebuffer error')); pump() } catch (x) { fail(x) } }
        ms.readyState === 'open' ? open() : ms.addEventListener('sourceopen', open, { once: true })
      } else if (m.type === 'error') fail('server: ' + m.value)
    } else { queue.push(e.data); pump() }
  }
}
async function whep(url) {
  const pc = new RTCPeerConnection({ iceServers: [] }); window.pc = pc
  pc.addTransceiver('video', { direction: 'recvonly' }); pc.addTransceiver('audio', { direction: 'recvonly' })
  const stream = new MediaStream(); v.srcObject = stream
  pc.ontrack = e => { S.tracks.push(e.track.kind); stream.addTrack(e.track) }
  await pc.setLocalDescription(await pc.createOffer())
  await new Promise(r => { if (pc.iceGatheringState === 'complete') r(); else { pc.onicegatheringstatechange = () => pc.iceGatheringState === 'complete' && r(); setTimeout(r, 3000) } })
  const r = await fetch(url, { method: 'POST', headers: { 'content-type': 'application/sdp' }, body: pc.localDescription.sdp })
  S.whep = r.status; const text = await r.text()
  if (!r.ok) return fail('WHEP ' + r.status + ' ' + text.slice(0, 160))
  S.answer = text.split(/\\r?\\n/).filter(l => /^(m=|a=rtpmap|a=fmtp|a=inactive|a=sendonly)/.test(l)).slice(0, 24)
  await pc.setRemoteDescription({ type: 'answer', sdp: text })
}
window.rtcStats = async () => {
  if (!window.pc) return null
  const out = {}; (await pc.getStats()).forEach(s => { if (s.type === 'inbound-rtp') out[s.kind] = { packets: s.packetsReceived, bytes: s.bytesReceived, frames: s.framesDecoded, samples: s.totalSamplesReceived, codec: s.codecId } })
  return out
}
</script></body></html>`

const SUPPORT_PAGE = `<!doctype html><html><body><script>
window.support = async spec => {
  const out = { mse: {}, canPlay: {}, webcodecs: {}, webrtc: {} }
  for (const t of spec.mse) out.mse[t] = MediaSource.isTypeSupported(t)
  const v = document.createElement('video')
  for (const t of spec.canPlay) out.canPlay[t] = v.canPlayType(t) || 'no'
  for (const [kind, codec] of spec.webcodecs) {
    try {
      const d = kind === 'video' ? window.VideoDecoder : window.AudioDecoder
      if (!d) { out.webcodecs[kind + ' ' + codec] = 'no API'; continue }
      const cfg = kind === 'video' ? { codec, codedWidth: 352, codedHeight: 288 } : { codec, sampleRate: 48000, numberOfChannels: 2 }
      out.webcodecs[kind + ' ' + codec] = (await d.isConfigSupported(cfg)).supported
    } catch (e) { out.webcodecs[kind + ' ' + codec] = 'error ' + String(e).slice(0, 60) }
  }
  for (const k of ['video', 'audio']) out.webrtc[k] = RTCRtpReceiver.getCapabilities(k).codecs.map(c => c.mimeType + (c.sdpFmtpLine ? ' ' + c.sdpFmtpLine : '')).filter((c, i, a) => a.indexOf(c) === i)
  return out
}
</script></body></html>`

async function play(browser, spec) {
  const server = await serve(spec, { lib, pages: { '/__probe__.html': PAGE } })
  const origin = 'http://127.0.0.1:' + server.address().port
  const ctx = await browser.newContext(realUa ? { userAgent: realUa } : {})
  const tab = await ctx.newPage()
  const out = { name: spec.name, kind: spec.kind, path: spec.path }
  const consoleErrors = []
  try {
    tab.on('pageerror', e => consoleErrors.push(String(e).slice(0, 200)))
    await tab.goto(origin + '/__probe__.html')
    const started = Date.now()
    await tab.evaluate(([k, u, m]) => window.startPlay(k, u, m), [spec.kind, spec.kind === 'mse' ? spec.path : origin + spec.path, spec.mse || 'std'])
    const samples = []
    while (Date.now() - started < spec.seconds * 1000) { await tab.waitForTimeout(250); samples.push(await tab.evaluate(() => window.sample())) }
    const first = f => { const s = samples.find(f); return s ? s.now - started : null }
    const last = samples[samples.length - 1] || {}
    const state = await tab.evaluate(() => window.S)
    Object.assign(out, {
      first_picture_ms: first(s => s.frames > 0), first_audio_ms: first(s => s.audio > 0),
      frames: last.frames || 0, size: last.w ? last.w + 'x' + last.h : null, audio_bytes: last.audio || 0,
      played_s: +(last.t || 0).toFixed(2), errors: state.errors.concat(consoleErrors),
      tracks: state.tracks, answer: state.answer || null, mime: state.mime || null, whep: state.whep ?? null,
      mse_sent: state.mseSent ?? null, hls: state.hls || null, ws_closed: state.wsClosed ?? null,
    })
    if (spec.kind === 'whep') out.stats = await tab.evaluate(() => window.rtcStats())
  } catch (e) { out.failed = String(e).slice(0, 300) }
  await ctx.close().catch(() => {})
  server.close()
  return out
}

let realUa = null
const result = { plays: [] }
let browser
try {
  browser = await pw.chromium.launch({ channel: job.channel || 'msedge', headless: true })
  const probe = await browser.newContext(); const page = await probe.newPage()
  result.ua = await page.evaluate(() => navigator.userAgent)
  // go2rtc takes a UA with " Safari/" and no " Chrome/" for Safari and redirects stream.mp4 to HLS: present the headed UA.
  if (result.ua.includes('HeadlessChrome/')) realUa = result.ua.replace('HeadlessChrome/', 'Chrome/')
  if (job.support) {
    // a page on 127.0.0.1 is a secure context, which WebCodecs needs (about:blank has no VideoDecoder)
    const host = await serve({ upstream: 'http://127.0.0.1:9' }, { pages: { '/support.html': SUPPORT_PAGE } })
    await page.goto('http://127.0.0.1:' + host.address().port + '/support.html')
    result.support = await page.evaluate(spec => window.support(spec), SUPPORT)
    host.close()
  }
  await probe.close()
  result.plays.push(...await Promise.all((job.plays || []).map(p => play(browser, p))))
} catch (e) {
  result.error = String(e).slice(0, 500)
} finally {
  if (browser) await browser.close().catch(() => {})
}
writeFileSync(outPath, JSON.stringify(result))
process.exit(0)

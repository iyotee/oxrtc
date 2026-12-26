// webrtc.html (go2rtc's "WebRTC Magic" page under its name) in a real browser
// (headless Edge, fake camera and microphone), oxrtc's page and go2rtc 1.9.15's
// own page side by side, each against each server:
//
//   node webrtc_page.mjs <oxrtc.exe> <go2rtc.exe> <ffmpeg.exe> [outdir]
//
// A small gateway in front of each run serves the page (oxrtc's from oxrtc,
// go2rtc's read from OXRTC_GO2RTC_WWW, default the refs clone: read, never
// copied into the repository) and sends /api/ws, upgrades included, to the
// server under test with the browser's Host and Origin kept (both servers
// check them). Cases: a viewer (?src=cam&media=video+audio) and a publisher
// (?dst=cam&media=camera+microphone) on each page against each server, timed to
// the first picture and the first byte; the producer go2rtc lists for each
// publisher; the links page's generated href for every radio value, equal to
// go2rtc's; a page opened on an insecure origin, with no stream named, with a
// stream the server lacks, and the two-way-audio note. Prints one JSON object;
// exits 0 when every check held.
import { spawn } from 'node:child_process'
import { createRequire } from 'node:module'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import http from 'node:http'
import net from 'node:net'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { freePort, startReference } from './whip_servers.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const from =
  process.env.OXRTC_PLAYWRIGHT_FROM ||
  Array.from({ length: 6 }, (_, i) => join(here, ...Array(i + 1).fill('..'), 'openIVR', 'frontend', 'package.json')).find(existsSync)
const { chromium } = createRequire(from)('playwright')
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const [oxrtcExe, go2rtcExe, ffmpegExe, outArg] = process.argv.slice(2)
if (!oxrtcExe || !go2rtcExe || !ffmpegExe) {
  console.error('usage: node webrtc_page.mjs <oxrtc.exe> <go2rtc.exe> <ffmpeg.exe> [outdir]')
  process.exit(2)
}
const www = process.env.OXRTC_GO2RTC_WWW || 'K:/LABS/CascadeProjects/refs/go2rtc/www'
const out = outArg || mkdtempSync(join(tmpdir(), 'webrtc-page-'))
mkdirSync(out, { recursive: true })
const rows = { checks: [], timings: {}, screenshots: [] }
const check = (name, ok, detail) => {
  console.error(`${ok ? 'ok  ' : 'FAIL'} ${name}${detail ? ' - ' + detail : ''}`)
  rows.checks.push({ name, ok: !!ok, detail })
  if (!ok) process.exitCode = 1
}
const getJson = async (url) => (await fetch(url, { signal: AbortSignal.timeout(8000) })).json()

// The two servers: oxrtc on its own free ports, go2rtc from the shared helper.
const ports = { api: await freePort(), rtsp: await freePort(), webrtc: await freePort() }
const dir = mkdtempSync(join(tmpdir(), 'webrtc-oxrtc-'))
writeFileSync(
  join(dir, 'oxrtc.yaml'),
  `api:\n  listen: "127.0.0.1:${ports.api}"\n  allow_unauthenticated: true\nrtsp:\n  listen: "127.0.0.1:${ports.rtsp}"\n  publish: streams\nwebrtc:\n  listen: "127.0.0.1:${ports.webrtc}"\nstreams:\n  cam:\n`,
)
const oxrtc = spawn(oxrtcExe, ['-c', join(dir, 'oxrtc.yaml')], { cwd: dir, stdio: 'ignore' })
let go2rtc = await startReference('go2rtc', go2rtcExe)
const servers = {
  oxrtc: { api: ports.api, rtsp: ports.rtsp },
  go2rtc: { api: Number(new URL(go2rtc.base).port), rtsp: go2rtc.rtsp },
}
for (let i = 0; i < 100; i++) {
  try { if ((await fetch(`http://127.0.0.1:${ports.api}/api`)).ok) break } catch (_) { /* starting */ }
  await sleep(100)
}
const producers = async (name) => {
  const cam = (await getJson(`http://127.0.0.1:${servers[name].api}/api/streams`)).cam || {}
  const list = cam.producers || []
  let bytes = 0
  for (const p of list) { bytes += p.bytes_recv || 0; for (const r of p.receivers || []) bytes += r.bytes || 0 }
  return { list, bytes }
}

/** The gateway: `pages` is 'oxrtc' (forwarded) or 'go2rtc' (webrtc.html and links.html read from disk), the socket goes to `api`. */
async function gateway(pages, api) {
  const pass = (req, res, port) => {
    const up = http.request({ host: '127.0.0.1', port, path: req.url, method: req.method, headers: req.headers }, (r) => { res.writeHead(r.statusCode, r.headers); r.pipe(res) })
    up.on('error', () => { res.writeHead(502); res.end('upstream down') })
    req.pipe(up)
  }
  const server = http.createServer((req, res) => {
    const path = new URL(req.url, 'http://x').pathname
    if (pages === 'go2rtc' && /^\/(webrtc|links)\.html$/.test(path)) {
      res.writeHead(200, { 'content-type': 'text/html' })
      return res.end(readFileSync(join(www, path.slice(1))))
    }
    pass(req, res, pages === 'oxrtc' && !path.startsWith('/api/') ? servers.oxrtc.api : servers[api].api)
  })
  server.on('upgrade', (req, socket, head) => {
    const up = net.connect(servers[api].api, '127.0.0.1', () => {
      let raw = `${req.method} ${req.url} HTTP/1.1\r\n`
      for (let i = 0; i < req.rawHeaders.length; i += 2) raw += `${req.rawHeaders[i]}: ${req.rawHeaders[i + 1]}\r\n`
      up.write(raw + '\r\n')
      if (head.length) up.write(head)
      socket.pipe(up)
      up.pipe(socket)
    })
    up.on('error', () => socket.destroy())
    socket.on('error', () => up.destroy())
  })
  await new Promise((r) => server.listen(0, '127.0.0.1', r))
  return { origin: `http://127.0.0.1:${server.address().port}`, port: server.address().port, close: () => server.close() }
}

const channel = process.env.OXRTC_BROWSER_CHANNEL === 'chromium' ? undefined : process.env.OXRTC_BROWSER_CHANNEL || 'msedge'
const browser = await chromium.launch({
  channel,
  headless: true,
  args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream', '--autoplay-policy=no-user-gesture-required', '--host-resolver-rules=MAP insecure.test 127.0.0.1'],
})
const context = await browser.newContext({ permissions: ['camera', 'microphone'], viewport: { width: 1000, height: 700 } })
// Where the time goes on each page: the socket, the first message, the connection, the first picture (ms since the page's start).
await context.addInitScript(() => {
  const t = (window.__t = {})
  const t0 = performance.now()
  const mark = (k) => { if (!(k in t)) t[k] = Math.round(performance.now() - t0) }
  const WS = window.WebSocket
  window.WebSocket = new Proxy(WS, {
    construct(target, args) {
      const ws = new target(...args)
      mark('ws_new')
      ws.addEventListener('open', () => mark('ws_open'))
      ws.addEventListener('message', () => mark('ws_first_message'))
      return ws
    },
  })
  const PC = window.RTCPeerConnection
  window.RTCPeerConnection = new Proxy(PC, {
    construct(target, args) {
      const pc = new target(...args)
      mark('pc_new')
      pc.addEventListener('connectionstatechange', () => mark('pc_' + pc.connectionState))
      return pc
    },
  })
  document.addEventListener('DOMContentLoaded', () => {
    mark('dom_ready')
    const v = document.getElementById('video')
    if (v) v.addEventListener('playing', () => mark('video_playing'))
  })
})
const feeders = []
const feed = (name) => {
  const url = `rtsp://127.0.0.1:${servers[name].rtsp}/cam`
  const args = ['-loglevel', 'error', '-re', '-f', 'lavfi', '-i', 'testsrc=size=640x360:rate=20', '-f', 'lavfi', '-i', 'sine=frequency=440:sample_rate=8000',
    '-c:v', 'libx264', '-preset', 'ultrafast', '-tune', 'zerolatency', '-g', '20', '-pix_fmt', 'yuv420p', '-c:a', 'pcm_alaw', '-ar', '8000', '-f', 'rtsp', '-rtsp_transport', 'tcp', url]
  const child = spawn(ffmpegExe, args, { stdio: 'ignore' })
  feeders.push(child)
  return child
}
async function until(fn, ms) {
  const end = Date.now() + ms
  while (Date.now() < end) { if (await fn()) return Date.now(); await sleep(100) }
  return 0
}
/** Opens `path` through a gateway and returns the page, its errors and the time it was opened. */
async function open(pages, api, path) {
  const gw = await gateway(pages, api)
  const page = await context.newPage()
  const errors = []
  page.on('pageerror', (e) => errors.push(String(e)))
  const t0 = Date.now()
  await page.goto(gw.origin + path, { waitUntil: 'domcontentloaded' })
  return { page, gw, errors, t0, done: async () => { await page.close(); gw.close() } }
}
const pictures = (page) => page.evaluate(() => { const v = document.getElementById('video'); return v.getVideoPlaybackQuality ? v.getVideoPlaybackQuality().totalVideoFrames : 0 })

try {
  // Publishers first (nothing feeds `cam` yet): the browser as a camera, each page against each server.
  // Against go2rtc in the order A B B A after a warm-up (a cold browser takes seconds to open its first camera), each on a fresh server.
  const fresh = async () => {
    await go2rtc.stop()
    go2rtc = await startReference('go2rtc', go2rtcExe)
    servers.go2rtc = { api: Number(new URL(go2rtc.base).port), rtsp: go2rtc.rtsp }
    await sleep(3000) // go2rtc registers its WebRTC routes seconds after its API answers
  }
  let round = 0
  for (const [pages, api] of [['oxrtc', 'go2rtc'], ['oxrtc', 'go2rtc'], ['go2rtc', 'go2rtc'], ['go2rtc', 'go2rtc'], ['oxrtc', 'go2rtc'], ['oxrtc', 'oxrtc'], ['go2rtc', 'oxrtc']]) {
    const warm = round++ === 0
    if (api === 'go2rtc') await fresh()
    const label = `publish: ${pages}'s page -> ${api}${warm ? ' (warm-up)' : ' #' + round}`
    const run = await open(pages, api, '/webrtc.html?dst=cam&media=camera+microphone')
    const seen = await until(async () => (await producers(api)).list.length > 0, 12000)
    if (api === 'go2rtc') {
      check(`${label}: the server lists a producer`, seen > 0, seen ? `${seen - run.t0} ms` : 'none')
      // The first media byte (a cold browser and a busy machine take seconds), then the growth over 2.5 s.
      const firstByte = await until(async () => (await producers(api)).bytes > 0, 20000)
      const before = (await producers(api)).bytes
      await sleep(2500)
      const now = await producers(api)
      const p = now.list[0] || {}
      check(`${label}: bytes grow`, now.bytes > before, `${before} -> ${now.bytes}`)
      check(`${label}: the producer is WebRTC over the socket`, /webrtc/.test(p.format_name || '') && /ws/.test(p.protocol || ''), `${p.format_name} ${p.protocol}`)
      rows.timings[label] = { first_producer_ms: seen ? seen - run.t0 : null, first_byte_ms: firstByte ? firstByte - run.t0 : null, medias: p.medias, format_name: p.format_name, protocol: p.protocol, marks: await run.page.evaluate(() => window.__t) }
    } else {
      // oxrtc's ingest is not wired to the socket on this tree (WHIPE2 and WHIPR2 each landed their half): the page says what the server answered, or media arrives.
      await sleep(2500)
      const note = pages === 'oxrtc' ? await run.page.locator('#message').innerText().catch(() => '') : ''
      const media = (await producers(api)).bytes
      if (pages === 'oxrtc') check(`${label}: media arrives, or the page says what the server answered`, media > 0 || /not supported/.test(note), `bytes ${media}; ${note}`)
      else console.error(`info ${label}: bytes ${media} (go2rtc's page shows nothing of a refusal)`)
      rows.timings[label] = { bytes: media, notice: note }
    }
    if (pages === 'oxrtc') {
      await until(() => run.page.evaluate(() => document.body.dataset.state === 'live'), 15000)
      const preview = await run.page.evaluate(() => ({ w: document.getElementById('video').videoWidth, state: document.body.dataset.state }))
      if (api === 'go2rtc') check(`${label}: preview plays and state is live`, preview.w === 640 && preview.state === 'live', JSON.stringify(preview))
    }
    check(`${label}: no script error`, run.errors.length === 0, run.errors.join(' | '))
    await run.done()
    if (api === 'go2rtc') {
      // Closing the page: the producer should leave with it (go2rtc's own page never closes its connection: it goes when ICE times out).
      const closed = Date.now()
      const gone = await until(async () => (await producers(api)).list.length === 0, pages === 'oxrtc' ? 5000 : 8000)
      rows.timings[label].producer_gone_after_ms = gone ? gone - closed : null
      if (pages === 'oxrtc') check(`${label}: the producer is gone with the page`, gone > 0, gone ? `${gone - closed} ms` : 'still there after 5 s')
      else console.error(`info ${label}: producer ${gone ? 'gone ' + (gone - closed) + ' ms' : 'still there 8 s'} after the page closed`)
    }
  }
  // A screen as the source (the fake UI picks one; informational where a headless browser has none).
  {
    const run = await open('oxrtc', 'go2rtc', '/webrtc.html?dst=cam&media=display+speaker')
    const seen = await until(async () => (await producers('go2rtc')).list.length > 0, 8000)
    const note = await run.page.locator('#message').innerText().catch(() => '')
    rows.timings['publish: oxrtc page display+speaker -> go2rtc'] = { producer: !!seen, notice: note, state: await run.page.evaluate(() => document.body.dataset.state) }
    console.error(`info display+speaker: ${seen ? 'producer' : 'no producer'} ${note}`)
    await run.done()
  }

  // Viewers: each page against each server, a stream FFmpeg feeds over RTSP.
  await go2rtc.stop()
  go2rtc = await startReference('go2rtc', go2rtcExe)
  servers.go2rtc = { api: Number(new URL(go2rtc.base).port), rtsp: go2rtc.rtsp }
  feed('oxrtc'); feed('go2rtc')
  await until(async () => (await producers('oxrtc')).list.length > 0 && (await producers('go2rtc')).list.length > 0, 15000)
  for (const [pages, api] of [['oxrtc', 'oxrtc'], ['oxrtc', 'go2rtc'], ['go2rtc', 'oxrtc'], ['go2rtc', 'go2rtc']]) {
    const label = `view: ${pages}'s page <- ${api}`
    const run = await open(pages, api, '/webrtc.html?src=cam&media=video+audio')
    const first = await until(() => run.page.evaluate(() => { const v = document.getElementById('video'); return v.videoWidth > 0 && v.currentTime > 0 }), 15000)
    check(`${label}: a picture arrives`, first > 0, first ? `${first - run.t0} ms` : 'none in 15 s')
    const a = await pictures(run.page)
    await sleep(2500)
    const b = await pictures(run.page)
    check(`${label}: frames keep coming`, b - a >= 25, `${b - a} in 2.5 s`)
    const size = await run.page.evaluate(() => { const v = document.getElementById('video'); return `${v.videoWidth}x${v.videoHeight}` })
    check(`${label}: the picture is the feed's`, size === '640x360', size)
    rows.timings[label] = { first_picture_ms: first ? first - run.t0 : null, frames_in_2500ms: b - a, size, marks: await run.page.evaluate(() => window.__t) }
    if (pages === 'oxrtc') {
      await run.page.screenshot({ path: join(out, `view-${api}.png`) })
      rows.screenshots.push(`view-${api}.png`)
      check(`${label}: the page says live`, (await run.page.evaluate(() => document.body.dataset.state)) === 'live')
    }
    check(`${label}: no script error`, run.errors.length === 0, run.errors.join(' | '))
    await run.done()
  }
  for (const f of feeders.splice(0)) f.kill()

  // Words of the page where the server answers with an error, or the query asks for nothing.
  for (const api of ['oxrtc', 'go2rtc']) {
    const run = await open('oxrtc', api, '/webrtc.html?src=nosuch&media=video+audio')
    await until(() => run.page.evaluate(() => document.body.dataset.state === 'failed'), 10000)
    const message = await run.page.locator('#message').innerText()
    check(`a stream the server lacks (${api}): the page names it`, /not found/.test(message), message)
    check(`a stream the server lacks (${api}): Try again is offered`, await run.page.locator('#again').isVisible())
    await run.done()
  }
  {
    const run = await open('oxrtc', 'oxrtc', '/webrtc.html')
    check('no stream named: the page says how to name one', /\?src=/.test(await run.page.locator('#message').innerText()))
    await run.done()
    const other = await open('oxrtc', 'oxrtc', '/webrtc.html?src=cam&media=nothing')
    check('a media value that names nothing is said', /names nothing/.test(await other.page.locator('#message').innerText()))
    await other.done()
    const talk = await open('oxrtc', 'oxrtc', '/webrtc.html?src=cam&media=video+audio+microphone')
    await sleep(300)
    check('two-way audio is said to be missing, the page still views', /Two-way audio is not available/.test(await talk.page.locator('#message').innerText()))
    await talk.done()
    const gw = await gateway('oxrtc', 'oxrtc')
    const bad = await context.newPage()
    await bad.goto(`http://insecure.test:${gw.port}/webrtc.html?dst=cam&media=camera+microphone`, { waitUntil: 'domcontentloaded' })
    await sleep(500)
    const notice = await bad.locator('#message').innerText()
    check('an insecure origin gets both ways out', /localhost/.test(notice) && /api\.tls_listen/.test(notice) && /reverse proxy/.test(notice), notice)
    await bad.screenshot({ path: join(out, 'insecure.png') })
    rows.screenshots.push('insecure.png')
    const viewer = await context.newPage()
    await viewer.goto(`http://insecure.test:${gw.port}/webrtc.html?src=cam&media=video+audio`, { waitUntil: 'domcontentloaded' })
    await sleep(800)
    check('a viewer needs no secure origin', (await viewer.evaluate(() => document.body.dataset.state)) !== 'unavailable')
    await bad.close(); await viewer.close(); gw.close()
  }

  // links.html: the generated webrtc.html href for every radio value, oxrtc's and go2rtc's.
  const hrefs = {}
  for (const [name, pages] of [['go2rtc', 'go2rtc'], ['oxrtc', 'oxrtc']]) {
    const run = await open(pages, name, '/links.html?src=cam')
    await sleep(1200)
    hrefs[name] = {}
    for (const value of ['video+audio', 'video+audio+microphone', 'camera+microphone', 'display+speaker']) {
      await run.page.locator(`input[name="webrtc"][value="${value}"]`).check()
      await sleep(100)
      hrefs[name][value] = name === 'go2rtc'
        ? await run.page.evaluate(() => { const a = document.getElementById('local'); return new URL(a.href).pathname.split('/').pop() + new URL(a.href).search })
        : await run.page.evaluate(() => { const i = [...document.querySelectorAll('.link input')].find((x) => /webrtc\.html/.test(x.value)); return i ? new URL(i.value).pathname.split('/').pop() + new URL(i.value).search : '' })
    }
    if (name === 'oxrtc') { await run.page.screenshot({ path: join(out, 'links.png'), fullPage: true }); rows.screenshots.push('links.png') }
    await run.done()
  }
  for (const value of Object.keys(hrefs.go2rtc)) check(`links.html, ${value}: the same href as go2rtc's`, hrefs.go2rtc[value] === hrefs.oxrtc[value] && hrefs.oxrtc[value] !== '', `${hrefs.go2rtc[value]} | ${hrefs.oxrtc[value]}`)
  rows.hrefs = hrefs
} catch (error) {
  check('the run', false, String((error && error.stack) || error))
} finally {
  for (const f of feeders) f.kill()
  await browser.close()
  oxrtc.kill()
  await go2rtc.stop()
}
// Leave at once, whatever a failed run left listening (a gateway of a page that threw), once the report is written.
process.stdout.write(JSON.stringify(rows, null, 1) + '\n', () => process.exit(process.exitCode || 0))

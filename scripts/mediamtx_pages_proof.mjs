// MediaMTX's page addresses in a real browser (F11 WHIPR3): headless Edge through
// Playwright against the real oxrtc binary, a real camera (go2rtc serving
// FFmpeg's test card), the player at `/<name>/` and the publish page at
// `/<name>/publish`, which publishes the browser's fake camera into a second
// stream, as `/publish.html?dst=` does (both post to `POST /api/webrtc?dst=`).
//
//   node scripts/mediamtx_pages_proof.mjs <oxrtc exe> <go2rtc exe> <ffmpeg exe> <playwright dir> <out dir>
//
// The playwright dir is a `node_modules/playwright` (openIVR's frontend has one).
// Proves: a browser with no session is sent to the root's login page and back to
// `/cam/publish`; `/cam` is redirected to `/cam/`; the player at `/cam/` plays
// the camera over WebRTC and every request it makes is the root's (`/ui/...`,
// `/api/...`, never `/cam/ui/...`); the publish page names the stream `cam` in
// its field and loads every file; neither page raises an error; the nav links
// and the skip link stay on the right addresses; 390 px wide, nothing overflows.
import { spawn } from 'node:child_process'
import net from 'node:net'
import dgram from 'node:dgram'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { createRequire } from 'node:module'

const [exe, go2rtc, ffmpeg, playwrightDir, out] = process.argv.slice(2)
if (!out) throw new Error('usage: mediamtx_pages_proof.mjs <oxrtc exe> <go2rtc exe> <ffmpeg exe> <playwright dir> <out dir>')
const { chromium } = createRequire(import.meta.url)(playwrightDir)
fs.mkdirSync(out, { recursive: true })
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'mtx-pages-proof-'))
const sleep = ms => new Promise(r => setTimeout(r, ms))
const TOKEN = 'proof-token-' + Math.random().toString(16).slice(2)
const checks = []
const check = (name, ok, detail = '') => { checks.push({ name, ok }); console.log((ok ? 'PASS ' : 'FAIL ') + name + (detail ? ' - ' + detail : '')) }

/** A port free for TCP and UDP both, probed just now. */
async function freePort() {
  for (;;) {
    const port = await new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)) }) })
    const udp = await new Promise(r => { const s = dgram.createSocket('udp4'); s.once('error', () => r(false)); s.bind(port, '127.0.0.1', () => s.close(() => r(true))) })
    if (udp) return port
  }
}
/** Ends a process this script started and the ones it started. */
const kill = child => {
  if (child.exitCode !== null || !child.pid) return
  if (process.platform === 'win32') spawn('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore' })
  else child.kill()
}
const waitPort = async (port, what) => {
  for (let i = 0; i < 300; i++) {
    if (await new Promise(r => { const c = net.connect(port, '127.0.0.1', () => { c.destroy(); r(true) }); c.on('error', () => r(false)) })) return
    await sleep(100)
  }
  throw new Error(what + ' did not listen on ' + port)
}

const ports = []
for (let i = 0; i < 6; i++) ports.push(await freePort())
const [camApi, camRtsp, camWebrtc, api, rtsp, webrtc] = ports
const logOf = name => fs.openSync(path.join(work, name + '.log'), 'w')
fs.writeFileSync(path.join(work, 'go2rtc.yaml'),
  `api:\n  listen: "127.0.0.1:${camApi}"\nrtsp:\n  listen: "127.0.0.1:${camRtsp}"\nwebrtc:\n  listen: "127.0.0.1:${camWebrtc}"\n` +
  `ffmpeg:\n  bin: "${ffmpeg.replaceAll('\\', '/')}"\nstreams:\n  card: "ffmpeg:virtual?video=testsrc&size=640x360#video=h264"\n`)
const camera = spawn(go2rtc, ['-config', path.join(work, 'go2rtc.yaml')], { cwd: work, stdio: ['ignore', logOf('go2rtc'), logOf('go2rtc')] })
await waitPort(camRtsp, 'go2rtc')
fs.writeFileSync(path.join(work, 'oxrtc.yaml'),
  `api:\n  listen: "127.0.0.1:${api}"\n  token: "${TOKEN}"\nrtsp:\n  listen: "127.0.0.1:${rtsp}"\nwebrtc:\n  listen: "127.0.0.1:${webrtc}"\n  candidates: []\n` +
  `streams:\n  cam: "rtsp://127.0.0.1:${camRtsp}/card"\n  selfie: "publisher:"\n`)
const server = spawn(exe, ['-c', path.join(work, 'oxrtc.yaml')], { cwd: work, stdio: ['ignore', logOf('oxrtc'), logOf('oxrtc')] })
await waitPort(api, 'oxrtc')
const base = `http://127.0.0.1:${api}`
const auth = { Authorization: 'Bearer ' + TOKEN }
// The camera is held open first: go2rtc starts its FFmpeg for the first reader, and
// a viewer that comes before it is up is answered "no source delivered tracks".
const held = await fetch(`${base}/api/preload?src=cam&video`, { method: 'PUT', headers: auth })
check('the camera is held open', held.status === 200, String(held.status))

const browser = await chromium.launch({ channel: 'msedge', headless: true, args: ['--autoplay-policy=no-user-gesture-required',
  '--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream', '--allow-loopback-in-peer-connection'] })
const errors = []
const failed = []
const until = async (fn, ms = 20000) => {
  const end = Date.now() + ms
  for (;;) { const r = await fn(); if (r) return r; if (Date.now() > end) return null; await sleep(150) }
}
// A publisher's Stop closes its peer connection and then deletes the session, which
// the server may have ended already on the connection's close: `404` is that case.
const ended = url => new URL(url).pathname.startsWith('/api/webrtc/')
const watch = page => {
  page.on('console', m => { if (m.type() === 'error' && !(/status of 404/.test(m.text()) && m.location().url && ended(m.location().url))) errors.push(m.text()) })
  page.on('pageerror', e => errors.push(String(e)))
  page.on('response', r => { if (r.status() >= 400 && !r.url().endsWith('/favicon.ico') && !(r.status() === 404 && r.request().method() === 'DELETE' && ended(r.url()))) failed.push(r.status() + ' ' + new URL(r.url()).pathname) })
}
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  const page = await context.newPage()
  watch(page)

  // No session: the publish page's address sends the browser to the root's login page, and back.
  await page.goto(base + '/cam/publish')
  await page.waitForURL(/\/login\.html/)
  check('the login page is the root\'s, asked to come back to cam/publish',
    new URL(page.url()).pathname === '/login.html' && new URL(page.url()).searchParams.get('next') === 'cam/publish', page.url())
  await page.fill('#token', TOKEN)
  await page.click('#submit')
  await page.waitForURL(url => url.pathname === '/cam/publish')
  await page.waitForSelector('#dst')
  const requests = []
  page.on('request', r => requests.push(new URL(r.url()).pathname))
  check('the publish page names its stream in the field', (await page.inputValue('#dst')) === 'cam')
  check('its address stayed /cam/publish', new URL(page.url()).pathname === '/cam/publish', page.url())
  const base1 = await page.evaluate(() => document.baseURI)
  check('the base is the root', base1 === base + '/', base1)
  const skip = await page.getAttribute('a.skip', 'href')
  check('the skip link keeps the page', skip === 'cam/publish#main', String(skip))
  const nav = await page.getAttribute('header.top nav a[href="config.html"]', 'href')
  const navResolved = await page.evaluate(() => document.querySelector('header.top nav a[href="config.html"]').href)
  check('a link of the nav is the root\'s', nav === 'config.html' && navResolved === base + '/config.html', navResolved)
  await page.screenshot({ path: `${out}/1-publish.png`, fullPage: true })
  const narrow = await context.newPage()
  watch(narrow)
  await narrow.setViewportSize({ width: 390, height: 800 })
  await narrow.goto(base + '/cam/publish')
  await narrow.waitForSelector('#dst')
  const over = await narrow.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)
  check('390 px wide, nothing overflows sideways', over <= 0, 'overflow ' + over)
  await narrow.screenshot({ path: `${out}/2-publish-390.png`, fullPage: true })
  await narrow.close()

  // `/cam` is redirected, the player plays the camera and asks the root for everything.
  const player = await context.newPage()
  watch(player)
  const seen = []
  player.on('request', r => seen.push(r.method() + ' ' + new URL(r.url()).pathname))
  await player.goto(base + '/cam')
  check('/cam is redirected to /cam/', new URL(player.url()).pathname === '/cam/', player.url())
  const played = await until(async () => player.evaluate(() => {
    const v = document.querySelector('video')
    return v && v.videoWidth > 0 && v.currentTime > 0.5 ? { width: v.videoWidth, time: v.currentTime } : null
  }), 30000)
  check('the player at /cam/ plays the camera', !!played, JSON.stringify(played))
  await player.screenshot({ path: `${out}/3-player.png`, fullPage: true })
  const under = seen.filter(line => /\s\/cam\/(ui|api)\//.test(line))
  check('none of its requests went under /cam/', under.length === 0, under.slice(0, 3).join(' | '))
  check('it asked the root for its script and its offer', seen.includes('GET /ui/player.js') && seen.some(l => l.startsWith('POST /api/webrtc')), seen.slice(0, 8).join(' | '))
  const title = await player.textContent('#title')
  check('the title names the stream', /cam/.test(title || ''), String(title))
  // Each of the two publish addresses puts the fake camera into `selfie`, a
  // reader gets a picture of it, and Stop ends the session.
  for (const address of ['/selfie/publish', '/publish.html?dst=selfie']) {
    const sender = await context.newPage()
    watch(sender)
    await sender.goto(base + address)
    await sender.waitForSelector('#start:not([disabled])')
    await sender.click('#start')
    const state = await until(async () => (await sender.textContent('#state'))?.trim() === 'publishing')
    check(`${address} publishes to this server`, !!state, `${await sender.textContent('#state')} ${await sender.textContent('#message')}`)
    const picture = await until(async () => {
      const reply = await fetch(`${base}/api/frame.mp4?src=selfie`, { headers: auth })
      const size = (await reply.arrayBuffer()).byteLength
      return reply.status === 200 && size > 1000 ? size : null
    })
    check(`a reader gets a picture of what ${address} sends`, !!picture, String(picture))
    await sender.screenshot({ path: `${out}/4-publishing-${address.includes('?') ? 'html' : 'name'}.png`, fullPage: true })
    await sender.click('#stop')
    await until(async () => (await sender.textContent('#state'))?.trim() !== 'publishing')
    await sender.close()
  }
  check('no request failed', failed.length === 0, failed.join(' | '))
  check('no page error', errors.length === 0, errors.join(' | ').slice(0, 300))
  void requests
} catch (error) {
  check('the proof ran to its end', false, String(error && error.stack || error))
} finally {
  await browser.close().catch(() => {})
  for (const child of [server, camera]) kill(child)
  fs.writeFileSync(`${out}/proof.json`, JSON.stringify(checks, null, 2))
  console.log(checks.every(c => c.ok) ? 'ALL PASS' : 'FAILED: ' + checks.filter(c => !c.ok).map(c => c.name).join('; '))
  process.exit(checks.every(c => c.ok) ? 0 : 1)
}

// The maintenance slate in a real browser (F24P3): headless Edge through
// Playwright against the real oxrtc binary, a real camera (go2rtc serving
// FFmpeg's test card), the web interface's streams page and the player.
//
//   node scripts/slate_page_proof.mjs <oxrtc exe> <go2rtc exe> <ffmpeg exe> <playwright dir> <out dir>
//
// The playwright dir is a `node_modules/playwright` (openIVR's frontend has one).
// Proves: the streams page lists a stream with a Slate button; the button asks
// for a text and a time and shows the slate; the badge `slate: forced <clock>`
// runs; the player (WebRTC, then MSE) never reconnects and its picture goes
// from the camera's test card to a flat slate and back; lifting restores the
// camera; a camera that goes away shows `slate: away` on a stream with the
// `always_available` section; the page's own words are read, never HTML.
import { spawn } from 'node:child_process'
import net from 'node:net'
import dgram from 'node:dgram'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { createRequire } from 'node:module'

const [exe, go2rtc, ffmpeg, playwrightDir, out] = process.argv.slice(2)
if (!out) throw new Error('usage: slate_page_proof.mjs <oxrtc exe> <go2rtc exe> <ffmpeg exe> <playwright dir> <out dir>')
const { chromium } = createRequire(import.meta.url)(playwrightDir)
fs.mkdirSync(out, { recursive: true })
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'slate-proof-'))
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
/** Ends a process this script started and the ones it started (go2rtc's FFmpeg). */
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
  `streams:\n  plain: "rtsp://127.0.0.1:${camRtsp}/card"\n  kept: "rtsp://127.0.0.1:${camRtsp}/card"\n` +
  `always_available:\n  streams: [kept]\n  connect_ms: 8000\n  quiet_ms: 2000\n  after_ms: 500\n`)
const server = spawn(exe, ['-c', path.join(work, 'oxrtc.yaml')], { cwd: work, stdio: ['ignore', logOf('oxrtc'), logOf('oxrtc')] })
await waitPort(api, 'oxrtc')
const base = `http://127.0.0.1:${api}`

// Both streams held open first: go2rtc starts its FFmpeg for the first reader, and a
// viewer that comes before it is up is answered "no source delivered tracks" (the
// player tries again; the proof is about the slate, not about that start).
const auth = { Authorization: 'Bearer ' + TOKEN }
for (const name of ['plain', 'kept']) {
  const held = await fetch(`${base}/api/preload?src=${name}&video`, { method: 'PUT', headers: auth })
  check(`${name} is held open and its camera is up`, held.status === 200, String(held.status))
}
const browser = await chromium.launch({ channel: 'msedge', headless: true, args: ['--autoplay-policy=no-user-gesture-required'] })
const errors = []
const shot = async (page, name) => page.screenshot({ path: `${out}/${name}.png`, fullPage: true })
/** The video's picture, as a luma deviation (a test card is busy, a slate flat) and its size. */
const look = page => page.evaluate(() => {
  const v = document.querySelector('video')
  if (!v || !v.videoWidth) return null
  const c = document.createElement('canvas'); c.width = 64; c.height = 36
  const g = c.getContext('2d'); g.drawImage(v, 0, 0, 64, 36)
  const d = g.getImageData(0, 0, 64, 36).data
  let sum = 0, sq = 0, n = 0
  for (let i = 0; i < d.length; i += 4) { const y = 0.2126 * d[i] + 0.7152 * d[i + 1] + 0.0722 * d[i + 2]; sum += y; sq += y * y; n++ }
  const mean = sum / n
  return { stdev: Math.sqrt(Math.max(0, sq / n - mean * mean)), width: v.videoWidth, height: v.videoHeight, time: v.currentTime, frames: v.getVideoPlaybackQuality ? v.getVideoPlaybackQuality().totalVideoFrames : 0 }
})
const until = async (what, fn, ms = 20000) => {
  const end = Date.now() + ms
  for (;;) { const r = await fn(); if (r) return r; if (Date.now() > end) return null; await sleep(150) }
}
const SLATE = 30
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } })
  const page = await context.newPage()
  page.on('console', m => { if (m.type() === 'error') errors.push(m.text()) })
  page.on('pageerror', e => errors.push(String(e)))
  await page.goto(base + '/index.html')
  await page.waitForURL(/login\.html/)
  await page.fill('#token', TOKEN)
  await page.click('#submit')
  await page.waitForURL(url => url.pathname.endsWith('/index.html'))
  await page.waitForSelector('tr[data-name="plain"]')

  // A viewer of `plain` over WebRTC, in a page of its own.
  const player = await context.newPage()
  const offers = []
  const sockets = []
  player.on('request', r => { if (r.method() === 'POST' && r.url().includes('/api/webrtc')) offers.push(Date.now()) })
  player.on('websocket', w => sockets.push(w.url()))
  player.on('pageerror', e => errors.push(String(e)))
  await player.goto(`${base}/stream.html?src=plain&mode=webrtc`)
  const first = await until('camera', async () => { const l = await look(player); return l && l.stdev > SLATE && l.time > 0.5 ? l : null })
  check('WebRTC shows the camera first', !!first, JSON.stringify(first))
  const sessionsBefore = offers.length
  await shot(player, '1-camera')

  // The button: a dialog asks for the text and the time, and the slate shows.
  const row = page.locator('tr[data-name="plain"]')
  check('the row has a Slate button', (await row.locator('button', { hasText: /^Slate$/ }).count()) === 1)
  await row.locator('button', { hasText: /^Slate$/ }).click()
  await page.waitForSelector('dialog[open] #slate-text')
  check('the dialog says what it does', (await page.locator('dialog[open]').innerText()).includes('stay connected'))
  await page.fill('#slate-text', 'BACK AT 5 <img src=x onerror="document.title=1">')
  await page.selectOption('#slate-for', '900')
  await shot(page, '2-dialog')
  await page.click('dialog[open] button.primary')
  // `slate: forced (set)` until the first reader's slate runs, then the clock.
  const badge = await until('badge', async () => {
    const found = (await row.locator('.badge.slate').count()) ? await row.locator('.badge.slate').first().innerText() : null
    return found && /\d\d:\d\d:\d\d/.test(found) ? found : null
  }, 12000)
  check('the page shows the badge slate: forced and a clock', !!badge && /^slate: forced \d\d:\d\d:\d\d$/.test(badge), String(badge))
  const t0 = badge
  await sleep(2200)
  const t1 = await row.locator('.badge.slate').first().innerText()
  check('the clock runs between two refreshes', t0 !== t1, `${t0} -> ${t1}`)
  const said = await row.innerText()
  check('the text is read, never run as HTML', said.includes('BACK AT 5 <img') && (await page.title()) !== '1')
  check('the listing says until when', /until /.test(said))
  const flat = await until('slate picture', async () => { const l = await look(player); return l && l.stdev < SLATE ? l : null }, 15000)
  check('the player shows the flat slate through the same session', !!flat && offers.length === sessionsBefore, JSON.stringify(flat) + ' offers=' + offers.length)
  await shot(player, '3-slate')
  await shot(page, '3-badge')
  const during = await look(player)
  await sleep(1500)
  const later = await look(player)
  check('the picture keeps playing under the slate', later && during && later.time > during.time && later.frames > during.frames, `${during && during.time} -> ${later && later.time}`)

  // Lift: the button turns into Lift slate and the camera comes back.
  await row.locator('button', { hasText: /^Lift slate$/ }).click()
  const back = await until('camera again', async () => { const l = await look(player); return l && l.stdev > SLATE ? l : null }, 15000)
  check('lifting hands the camera back with the same session', !!back && offers.length === sessionsBefore, JSON.stringify(back) + ' offers=' + offers.length)
  check('the badge is gone', await until('no badge', async () => (await row.locator('.badge.slate').count()) === 0, 8000) === true)
  check('the button is Slate again', (await row.locator('button', { hasText: /^Slate$/ }).count()) === 1)

  // MSE: the same, over the WebSocket.
  const mse = await context.newPage()
  const msockets = []
  mse.on('websocket', w => msockets.push(w.url()))
  await mse.goto(`${base}/stream.html?src=plain&mode=mse`)
  const mfirst = await until('mse camera', async () => { const l = await look(mse); return l && l.stdev > SLATE && l.time > 0.5 ? l : null })
  check('MSE shows the camera first', !!mfirst, JSON.stringify(mfirst))
  const opened = msockets.length
  const forced = await (await fetch(`${base}/api/slate?src=plain&text=MAINTENANCE&for=60`, { method: 'POST', headers: { Authorization: 'Bearer ' + TOKEN } })).status
  check('POST /api/slate answers 200', forced === 200, String(forced))
  const mflat = await until('mse slate', async () => { const l = await look(mse); return l && l.stdev < SLATE ? l : null }, 15000)
  check('MSE shows the slate', !!mflat, JSON.stringify(mflat) + ' sockets=' + msockets.length)
  const mdel = await (await fetch(`${base}/api/slate?src=plain`, { method: 'DELETE', headers: { Authorization: 'Bearer ' + TOKEN } })).status
  const mback = await until('mse camera again', async () => { const l = await look(mse); return l && l.stdev > SLATE ? l : null }, 15000)
  check('MSE shows the camera again', mdel === 200 && !!mback, JSON.stringify(mback) + ' sockets=' + msockets.length)
  console.log('INFO MSE sockets opened by the page: ' + msockets.length + ' (before the slate: ' + opened + ')')
  await shot(mse, '4-mse')
  await mse.close()

  // A camera that goes away: the stream with the section shows `slate: away`.
  const kept = await context.newPage()
  await kept.goto(`${base}/stream.html?src=kept&mode=webrtc`)
  await until('kept camera', async () => { const l = await look(kept); return l && l.stdev > SLATE ? l : null })
  kill(camera)
  const away = await until('away badge', async () => {
    const r = page.locator('tr[data-name="kept"] .badge.slate')
    return (await r.count()) ? r.first().innerText() : null
  }, 30000)
  check('a camera that goes away shows slate: away on the page', !!away && /^slate: away/.test(away), String(away))
  const awayPicture = await until('away slate picture', async () => { const l = await look(kept); return l && l.stdev < SLATE ? l : null }, 20000)
  check('and its viewer sees the slate', !!awayPicture, JSON.stringify(awayPicture))
  await shot(page, '5-away')
  check('no page error', errors.length === 0, errors.join(' | ').slice(0, 300))
} catch (error) {
  check('the proof ran to its end', false, String(error && error.stack || error))
} finally {
  await browser.close().catch(() => {})
  for (const child of [server, camera]) kill(child)
  fs.writeFileSync(`${out}/proof.json`, JSON.stringify(checks, null, 2))
  console.log(checks.every(c => c.ok) ? 'ALL PASS' : 'FAILED: ' + checks.filter(c => !c.ok).map(c => c.name).join('; '))
  process.exit(checks.every(c => c.ok) ? 0 : 1)
}

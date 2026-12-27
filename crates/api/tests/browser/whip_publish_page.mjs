// oxrtc's own publish page (`/publish.html`) in a real browser (headless Edge,
// fake camera and microphone), driven the way a person drives it, against a
// reference server's WHIP endpoint until oxrtc takes publishers itself:
//
//   node whip_publish_page.mjs <oxrtc.exe> go2rtc   <go2rtc.exe>   [outdir]
//   node whip_publish_page.mjs <oxrtc.exe> mediamtx <mediamtx.exe> [outdir]
//
// The page is served by a real oxrtc; a small proxy in front of it sends the
// page's own `POST /api/webrtc?dst=<name>` (and the DELETE of the session it
// gets back) to the reference, so the page is the shipped one, same-origin,
// with no endpoint of anyone's choosing. Checks: the device lists, Start, the
// state and the numbers the page shows, what the reference received, Stop and
// the session gone, the page closed with the session gone, a stream the server
// does not have (the page says why), a refused permission, an insecure origin,
// and a screenshot of the page at a desktop's width and a phone's. Prints one
// JSON object; exits 0 when every check held.
import { spawn } from 'node:child_process'
import { createRequire } from 'node:module'
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs'
import http from 'node:http'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { freePort, startReference } from './whip_servers.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const from =
  process.env.OXRTC_PLAYWRIGHT_FROM ||
  ['..', '..', '..', '..', '..'].map((_, i) => join(here, ...Array(i + 4).fill('..'), 'openIVR', 'frontend', 'package.json')).find(existsSync)
const { chromium } = createRequire(from)('playwright')
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const [oxrtcExe, kind, refExe, outArg] = process.argv.slice(2)
if (!oxrtcExe || !['go2rtc', 'mediamtx'].includes(kind) || !refExe) {
  console.error('usage: node whip_publish_page.mjs <oxrtc.exe> go2rtc|mediamtx <exe> [outdir]')
  process.exit(2)
}
const out = outArg || mkdtempSync(join(tmpdir(), 'whip-page-'))
mkdirSync(out, { recursive: true })
const rows = { reference: kind, checks: [], screenshots: [] }
const check = (name, ok, detail) => {
  console.error(`${ok ? 'ok  ' : 'FAIL'} ${name}${detail ? ' - ' + detail : ''}`)
  rows.checks.push({ name, ok: !!ok, detail })
  if (!ok) process.exitCode = 1
}

// oxrtc, serving the pages, with its own credential.
const ports = { api: await freePort(), rtsp: await freePort(), webrtc: await freePort() }
const dir = mkdtempSync(join(tmpdir(), 'whip-oxrtc-'))
writeFileSync(
  join(dir, 'oxrtc.yaml'),
  `api:\n  listen: "127.0.0.1:${ports.api}"\n  username: tester\n  password: pw-for-the-test\nrtsp:\n  listen: "127.0.0.1:${ports.rtsp}"\nwebrtc:\n  listen: "127.0.0.1:${ports.webrtc}"\n`,
)
const oxrtc = spawn(oxrtcExe, ['-config', join(dir, 'oxrtc.yaml')], { cwd: dir, stdio: 'ignore' })
const reference = await startReference(kind, refExe)
const basic = 'Basic ' + Buffer.from('tester:pw-for-the-test').toString('base64')

// The proxy: the page's publish exchange to the reference, everything else to oxrtc.
const proxy = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://x')
  let target = { port: ports.api, path: req.url, headers: { ...req.headers, authorization: basic } }
  const publish = url.pathname === '/api/webrtc' && (url.searchParams.has('dst') || url.searchParams.has('id'))
  if (publish || url.pathname.startsWith('/cam/whip')) {
    const refPort = Number(new URL(reference.base).port)
    let path = req.url
    if (kind === 'mediamtx' && url.pathname === '/api/webrtc' && url.searchParams.has('dst')) path = `/${url.searchParams.get('dst')}/whip`
    target = { port: refPort, path, headers: { ...req.headers } }
  }
  const forward = http.request({ host: '127.0.0.1', port: target.port, path: target.path, method: req.method, headers: target.headers }, (up) => {
    res.writeHead(up.statusCode, up.headers)
    up.pipe(res)
  })
  forward.on('error', () => { res.writeHead(502); res.end('proxy: upstream down') })
  req.pipe(forward)
})
await new Promise((r) => proxy.listen(0, '127.0.0.1', r))
const origin = `http://127.0.0.1:${proxy.address().port}`
const insecure = `http://insecure.test:${proxy.address().port}`
for (let i = 0; i < 100; i++) {
  try { if ((await fetch(`http://127.0.0.1:${ports.api}/api`, { headers: { authorization: basic } })).ok) break } catch (_) { /* starting */ }
  await sleep(100)
}

const channel = process.env.OXRTC_BROWSER_CHANNEL === 'chromium' ? undefined : process.env.OXRTC_BROWSER_CHANNEL || 'msedge'
const launch = (extra) =>
  chromium.launch({ channel, headless: true, args: ['--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required', '--host-resolver-rules=MAP insecure.test 127.0.0.1', ...extra] })
const browser = await launch(['--use-fake-ui-for-media-stream'])
const state = (page) => page.locator('#state').innerText()
async function until(page, what, fn, ms = 20000) {
  const end = Date.now() + ms
  while (Date.now() < end) {
    if (await page.evaluate(fn)) return true
    await sleep(200)
  }
  return false
}
try {
  const context = await browser.newContext({ permissions: ['camera', 'microphone'], viewport: { width: 1280, height: 900 } })
  const page = await context.newPage()
  const errors = []
  page.on('pageerror', (e) => errors.push(String(e)))
  page.on('console', (m) => { if (m.type() === 'error' && !/404/.test(m.text())) errors.push(m.text()) })
  await page.goto(`${origin}/publish.html?dst=cam`, { waitUntil: 'domcontentloaded' })
  await until(page, 'ready', () => document.getElementById('state').textContent === 'idle' && document.getElementById('camera').value !== '')

  check('the stream name comes from the query', (await page.inputValue('#dst')) === 'cam')
  check('no insecure-context notice on a loopback page', await page.locator('#secure').isHidden())
  check('the codec lists hold what this browser sends', (await page.locator('#video-codec option').count()) > 2, String(await page.locator('#video-codec option').evaluateAll((o) => o.map((x) => x.textContent))))
  const cams = await page.locator('#camera option').evaluateAll((o) => o.map((x) => x.textContent))
  check('a camera is listed with its name', cams.length >= 1 && cams[0] !== 'none found', cams.join(' | '))
  await page.screenshot({ path: join(out, `page-${kind}-idle.png`) })

  // Start with H.264 and a cap (the settings are folded away until opened).
  await page.click('#more summary')
  await page.selectOption('#video-codec', 'video/H264')
  await page.fill('#video-kbps', '300')
  await page.click('#start')
  const up = await until(page, 'publishing', () => document.getElementById('state').textContent === 'publishing')
  check('the page reaches publishing', up, await state(page))
  await sleep(4000)
  const before = (await reference.listing()).bytes
  await sleep(2000)
  const listing = await reference.listing()
  check('the reference receives media', listing.producers === 1 && listing.bytes > before, `${before} -> ${listing.bytes}`)
  const numbers = await page.locator('#numbers').innerText()
  check('the numbers name the codec and the picture', /H264/.test(numbers) && /640x480/.test(numbers), numbers.replace(/\n/g, ' | '))
  const preview = await page.evaluate(() => { const v = document.getElementById('preview'); return { w: v.videoWidth, muted: v.muted, live: !!v.srcObject } })
  check('the preview plays, muted', preview.w === 640 && preview.muted && preview.live, JSON.stringify(preview))
  check('the form is locked while publishing', await page.locator('#dst').isDisabled() && await page.locator('#stop').isEnabled())
  await page.screenshot({ path: join(out, `page-${kind}-publishing.png`) })
  rows.screenshots.push(`page-${kind}-publishing.png`)
  const small = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, permissions: ['camera', 'microphone'] })
  const phone = await small.newPage()
  await phone.goto(`${origin}/publish.html?dst=cam`, { waitUntil: 'domcontentloaded' })
  await until(phone, 'ready', () => document.getElementById('state').textContent === 'idle')
  const overflow = await phone.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)
  check('a phone-width page has no horizontal scroll', overflow <= 0, `overflow ${overflow}px`)
  await phone.screenshot({ path: join(out, `page-${kind}-phone.png`), fullPage: true })
  rows.screenshots.push(`page-${kind}-phone.png`)
  await small.close()

  // Stop deletes the session.
  await page.click('#stop')
  await until(page, 'stopped', () => document.getElementById('state').textContent === 'stopped')
  await sleep(1500)
  check('Stop ends the session on the server', (await reference.listing()).producers === 0)
  check('the form is open again after Stop', await page.locator('#start').isEnabled() && await page.locator('#dst').isEnabled())

  // Closing the page ends it too (fetch with keepalive on pagehide).
  await page.click('#start')
  await until(page, 'publishing', () => document.getElementById('state').textContent === 'publishing')
  check('published again on the same page', (await reference.listing()).producers === 1)
  await page.goto('about:blank')
  await sleep(2500)
  check('closing the page ends the session', (await reference.listing()).producers === 0)

  // A source that is not a camera: nothing chosen is said, not sent.
  await page.goto(`${origin}/publish.html?dst=cam`, { waitUntil: 'domcontentloaded' })
  await until(page, 'ready', () => document.getElementById('state').textContent === 'idle')
  await page.selectOption('#video-source', 'none')
  await page.selectOption('#audio-source', 'none')
  await page.click('#start')
  await until(page, 'failed', () => document.getElementById('state').textContent === 'failed')
  check('with nothing chosen the page says so', /nothing to publish/i.test(await page.locator('#message').innerText()), await page.locator('#message').innerText())

  // A stream the server does not have (go2rtc answers 404 with its words).
  if (kind === 'go2rtc') {
    await page.goto(`${origin}/publish.html?dst=nosuch`, { waitUntil: 'domcontentloaded' })
    await until(page, 'ready', () => document.getElementById('state').textContent === 'idle')
    await page.click('#start')
    await until(page, 'failed', () => document.getElementById('state').textContent === 'failed')
    const message = await page.locator('#message').innerText()
    const hint = await page.locator('#hint').innerText()
    check('a missing stream is a 404 the page explains', /404/.test(message) && /Add the stream/.test(hint), `${message} / ${hint}`)
    check('the page does not retry a refusal', (await state(page)) === 'failed')
  }
  check('no script error on the page', errors.length === 0, errors.join(' | '))

  // An origin the browser calls insecure: the camera is off-limits and the page says why.
  const bad = await context.newPage()
  await bad.goto(`${insecure}/publish.html?dst=cam`, { waitUntil: 'domcontentloaded' })
  await until(bad, 'ready', () => document.getElementById('state').textContent === 'idle')
  const notice = await bad.locator('#secure').innerText()
  check('an insecure origin gets the explanation and no Start', /https, or localhost/.test(notice) && /insecure\.test/.test(notice) && await bad.locator('#start').isDisabled(), notice)
  await bad.screenshot({ path: join(out, `page-${kind}-insecure.png`) })
  rows.screenshots.push(`page-${kind}-insecure.png`)

  // A browser that refuses the camera.
  const refusing = await launch([])
  const denied = await refusing.newPage()
  await denied.goto(`${origin}/publish.html?dst=cam`, { waitUntil: 'domcontentloaded' })
  await until(denied, 'ready', () => document.getElementById('state').textContent === 'idle')
  await denied.click('#start')
  await until(denied, 'failed', () => document.getElementById('state').textContent === 'failed', 15000)
  const reason = await denied.locator('#message').innerText()
  check('a refused permission is explained', /did not let this page use/.test(reason), reason)
  await refusing.close()
} catch (error) {
  check('the run', false, String((error && error.stack) || error))
} finally {
  await browser.close()
  proxy.close()
  oxrtc.kill()
  await reference.stop()
}
console.log(JSON.stringify(rows, null, 1))

// The add page's finders and test-pattern builder in a real browser (F16
// FFAPI3): headless Edge through Playwright against the real `oxrtc` binary
// and the real FFmpeg. It checks, in the page's own words:
//   * Devices, Hardware and Files list what the routes answer, the hardware
//     table shows each engine as OK or ERROR with FFmpeg's error text, and a
//     "Use" puts the source into the form (the `...` of a hardware row selected);
//   * a name that is markup is shown as text (the devices route is answered
//     by a stub for that one check: names come from hardware);
//   * the Test pattern builder and the Files button are offered only for the
//     inputs `GET /api/ffmpeg` says this build reads (the rest of the proof
//     answers that route with every input on, so the builder is exercised on a
//     build that does not read them yet);
//   * a test pattern is built, submitted through the form and played;
//   * the form and /api/v1/config/streams work on the same streams (F21G3):
//     what one writes the other reads, redacted, and a tag read before the
//     form's write is refused after it;
//   * a server with ffmpeg.allow_devices off says which key allows the list and
//     shows no Files button; the keyboard alone drives a finder;
//   * no console error, no CSP violation, no request to another origin, no
//     horizontal overflow at 390 px.
//
//   node scripts/add_page_proof.mjs <oxrtc exe> <playwright dir> <out dir> [ffmpeg dir]
import { spawn, spawnSync } from 'node:child_process'
import net from 'node:net'
import dgram from 'node:dgram'
import fs from 'node:fs'
import path from 'node:path'
import { createRequire } from 'node:module'

const [exe, playwrightDir, out, ffmpegDir] = process.argv.slice(2)
if (!exe || !playwrightDir || !out) throw new Error('usage: add_page_proof.mjs <exe> <playwright dir> <out dir> [ffmpeg dir]')
const { chromium } = createRequire(import.meta.url)(playwrightDir)
fs.mkdirSync(out, { recursive: true })
const sleep = ms => new Promise(r => setTimeout(r, ms))
const TOKEN = 'proof-token-' + Math.random().toString(16).slice(2)
const checks = []
const check = (name, ok, detail = '') => { checks.push({ name, ok }); console.log((ok ? 'PASS ' : 'FAIL ') + name + (detail ? ' - ' + detail : '')) }
const env = { ...process.env, PATH: (ffmpegDir ? ffmpegDir + path.delimiter : '') + process.env.PATH }

// A port free for TCP and UDP both, probed just before use.
async function freePort() {
  // Windows keeps different ranges back for TCP and UDP: pick below the ephemeral range and bind both.
  for (let i = 0; i < 200; i++) {
    const port = 20000 + Math.floor(Math.random() * 20000)
    const tcp = await new Promise(r => { const s = net.createServer(); s.once('error', () => r(false)); s.listen(port, '127.0.0.1', () => s.close(() => r(true))) })
    if (!tcp) continue
    const udp = await new Promise(r => { const u = dgram.createSocket('udp4'); u.once('error', () => r(false)); u.bind(port, '127.0.0.1', () => u.close(() => r(true))) })
    if (udp) return port
  }
  throw new Error('no free port')
}

// One real media file for the Files list.
const media = path.join(out, 'media')
fs.mkdirSync(media, { recursive: true })
const clip = path.join(media, 'clip.mp4')
if (!fs.existsSync(clip)) {
  const made = spawnSync('ffmpeg', ['-v', 'error', '-f', 'lavfi', '-i', 'testsrc=size=320x180:rate=10', '-t', '2', '-pix_fmt', 'yuv420p', '-y', clip], { env })
  if (made.status !== 0) throw new Error('ffmpeg could not make the clip: ' + made.stderr)
}

async function start(allow) {
  const api = await freePort(), rtsp = await freePort(), webrtc = await freePort()
  const dir = fs.mkdtempSync(path.join(out, 'run-'))
  const file = path.join(dir, 'oxrtc.yaml')
  fs.writeFileSync(file, [
    'api:', `  listen: 127.0.0.1:${api}`, `  token: ${TOKEN}`, '  allow_stream_changes: true',
    'rtsp:', `  listen: 127.0.0.1:${rtsp}`, 'webrtc:', `  listen: 127.0.0.1:${webrtc}`,
    'ffmpeg:', `  allow_devices: ${allow}`, ...(allow ? ['  allow_files:', `    - ${JSON.stringify(media.replace(/\\/g, '/'))}`] : []), '',
  ].join('\n'))
  const child = spawn(exe, ['-c', file], { stdio: ['pipe', 'ignore', 'inherit'], env })
  const base = `http://127.0.0.1:${api}`
  for (let i = 0; i < 200; i++) {
    try { const r = await fetch(base + '/api', { headers: { Authorization: 'Bearer ' + TOKEN } }); if (r.ok) return { child, base } } catch { /* not yet */ }
    await sleep(150)
  }
  child.kill()
  throw new Error('oxrtc did not answer')
}

const browser = await chromium.launch({ channel: 'msedge', headless: true })
const errors = [], foreign = [], violations = []

async function open(server, viewport = { width: 1280, height: 1000 }) {
  const context = await browser.newContext({ viewport })
  await context.addInitScript(() => document.addEventListener('securitypolicyviolation', e => (window.__csp = (window.__csp || []).concat(e.violatedDirective + ' ' + e.blockedURI))))
  const page = await context.newPage()
  // A 403 or 404 the page asked for and explains is the browser's own note about the request, not a script error.
  page.on('console', m => { if (m.type() === 'error' && !/Failed to load resource.*\b(403|404)\b/.test(m.text())) errors.push(m.text()) })
  page.on('pageerror', e => errors.push(String(e)))
  page.on('request', r => { if (!r.url().startsWith(server.base) && !r.url().startsWith('data:') && !r.url().startsWith('blob:')) foreign.push(r.url()) })
  await page.goto(server.base + '/add.html')
  await page.waitForURL(/login\.html/)
  await page.fill('#token', TOKEN)
  await page.click('#submit')
  await page.waitForURL(u => u.pathname.endsWith('/add.html'))
  await page.waitForSelector('section.finders')
  return page
}
const csp = async page => { const v = await page.evaluate(() => window.__csp || []); violations.push(...v); return v }
const sourceValues = page => page.locator('#sources input').evaluateAll(list => list.map(i => i.value))

const server = await start(true)
const closed = await start(false)
try {
  const page = await open(server)
  const shot = name => page.screenshot({ path: `${out}/${name}.png`, fullPage: true })
  // What the page offers is what the server says it reads, unstubbed.
  // After the page's own request: the server runs one at a time and says 503 to a second.
  await page.waitForFunction(() => /^FFmpeg /.test(document.querySelector('.ffmpeg-facts').textContent))
  const facts = await page.evaluate(() => fetch('api/ffmpeg').then(r => r.json()))
  console.log('inputs this build reads: ' + JSON.stringify(facts.inputs))
  check('the builder shows exactly where the server reads a test pattern', (await page.locator('details.virtual').isVisible()) === facts.inputs.virtual)
  check('Files shows exactly where the server reads a file', (await page.locator('button:has-text("Files")').count() === 1) === facts.inputs.files)

  // The rest of the proof drives the builder and the files list: say this build reads them.
  await page.route('**/api/ffmpeg', async route => {
    const response = await route.fetch()
    const body = await response.json()
    body.inputs = { files: true, virtual: true, drawtext: true }
    await route.fulfill({ response, json: body })
  })
  await page.reload()
  await page.waitForSelector('section.finders .row button:has-text("Files")')
  check('the add page has the three finder buttons and the builder', (await page.locator('section.finders .row button').allInnerTexts()).includes('Devices') && await page.locator('details.virtual').isVisible())

  // Devices: the real route first (what this build lists), then a stub for the markup check.
  await page.click('button:has-text("Devices")')
  await page.waitForFunction(() => document.querySelector('.finder-out table, .finder-out .notice'))
  const real = await page.locator('.finder-out').innerText()
  check('Devices shows a table or says none were found', /found|None found/.test(real), real.replace(/\s+/g, ' ').slice(0, 120))
  await shot('1-devices')
  const hostile = '<img src=x onerror="window.__pwned=1">'
  await page.route('**/api/ffmpeg/devices', route => route.fulfill({
    status: 200, contentType: 'application/json',
    body: JSON.stringify({ sources: [{ name: hostile, info: '<b>info</b>', url: 'ffmpeg:device?video=0&input_format=mjpeg#video=h264' }, { name: 'Microphone', info: 'audio', url: 'ffmpeg:device?audio=hw%3A0#audio=opus' }] }),
  }))
  await page.click('button:has-text("Devices")')
  await page.waitForSelector('table.finder-table')
  check('a device name that is markup is shown as text', (await page.locator('table.finder-table th[scope=row]').first().innerText()) === hostile && (await page.evaluate(() => !window.__pwned && document.querySelectorAll('.finder-out img, .finder-out b').length === 0)))
  check('the table has headers and a Use on each row', (await page.locator('table.finder-table th[scope=col]').count()) >= 4 && (await page.locator('table.finder-table button:has-text("Use")').count()) === 2)
  await page.getByRole('button', { name: 'Use Microphone' }).click()
  check('Use fills the first empty source field', (await sourceValues(page))[0] === 'ffmpeg:device?audio=hw%3A0#audio=opus', JSON.stringify(await sourceValues(page)))
  await page.unroute('**/api/ffmpeg/devices')

  // Hardware: the real probe (tens of seconds on some machines).
  await page.click('button:has-text("Hardware")')
  await page.waitForSelector('table.finder-table', { timeout: 120000 })
  const rows = await page.locator('table.finder-table tbody tr').evaluateAll(trs => trs.map(tr => ({ engine: tr.querySelector('th').textContent, status: tr.querySelector('.badge').textContent, info: tr.children[2].textContent, url: tr.querySelector('code').textContent })))
  console.log('hardware rows: ' + rows.map(r => `${r.engine}=${r.status}`).join(' '))
  check('the hardware table lists engines as OK or ERROR', rows.length > 0 && rows.every(r => ['OK', 'ERROR'].includes(r.status)))
  check('an ERROR row carries FFmpeg\'s error text', rows.filter(r => r.status === 'ERROR').every(r => r.info.length > 0))
  const colours = await page.evaluate(() => ({ ok: getComputedStyle(document.querySelector('.badge.state-running') || document.body).color, bad: getComputedStyle(document.querySelector('.badge.state-failed') || document.body).color }))
  check('OK and ERROR are told by colour as well as by the word', colours.ok !== colours.bad, JSON.stringify(colours))
  await shot('2-hardware')
  const good = rows.find(r => r.status === 'OK')
  if (good) {
    await page.locator('table.finder-table tbody tr', { hasText: good.engine }).first().locator('button').click()
    const values = await sourceValues(page)
    check('Use on a hardware row fills a new field with the dots selected', values[1] === good.url && await page.evaluate(() => { const i = document.activeElement; return i.value.slice(i.selectionStart, i.selectionEnd) === '...' }), JSON.stringify(values))
  } else {
    check('Use on a hardware row fills a new field with the dots selected', false, 'no engine is OK on this machine')
  }

  // Files.
  await page.click('button:has-text("Files")')
  await page.waitForSelector('table.finder-table')
  check('Files lists the clip under ffmpeg.allow_files', (await page.locator('table.finder-table th[scope=row]').allInnerTexts()).includes('clip.mp4'))
  await page.getByRole('button', { name: 'Use clip.mp4' }).click()
  const filled = await sourceValues(page)
  check('Use on a file fills the source with its ffmpeg: address', filled[filled.length - 1].startsWith('ffmpeg:') && filled[filled.length - 1].endsWith('clip.mp4'), filled[filled.length - 1])
  await shot('3-files')

  // A test pattern, built, submitted and played.
  const stamp = page.locator('#virtual-stamp')
  await page.click('details.virtual summary')
  await page.selectOption('#virtual-size', '640x360')
  await page.fill('#virtual-rate', '10')
  await stamp.check()
  await page.click('button:has-text("Use this test pattern")')
  const stamped = (await sourceValues(page)).find(v => v.startsWith('ffmpeg:virtual'))
  check('the builder writes go2rtc\'s source text', stamped === 'ffmpeg:virtual?video=testsrc&size=640x360&rate=10#video=h264#drawtext=x=10:y=10:fontsize=24:fontcolor=white', stamped)
  await stamp.uncheck()
  await page.click('button:has-text("Use this test pattern")')
  const built = (await sourceValues(page)).filter(v => v.startsWith('ffmpeg:virtual')).pop()
  check('without the clock the text has no drawtext', built === 'ffmpeg:virtual?video=testsrc&size=640x360&rate=10#video=h264', built)
  await page.fill('#virtual-rate', '0')
  await page.press('#virtual-rate', 'Enter')
  check('Enter in a builder field builds, never submits the form, and a bad rate is refused', (await page.locator('details.virtual .notice.bad').count()) === 1 && page.url().endsWith('add.html'))
  await shot('4-virtual')
  // Keep only the pattern as the stream's source, then save it.
  await page.locator('#sources li').evaluateAll((lis, keep) => lis.forEach(li => { if (li.querySelector('input').value !== keep) li.remove() }), built)
  await page.fill('#name', 'pattern1')
  await page.click('button:has-text("Add the stream")')
  await page.waitForSelector('#result .notice')
  const saved = (await page.locator('#result .notice').first().getAttribute('class')).includes('ok')
  const said = (await page.locator('#result').innerText()).replace(/\s+/g, ' ')
  if (saved) {
    check('the pattern is saved as a stream through the form', true)
    await page.goto(server.base + '/stream.html?src=pattern1')
    let played = true
    try {
      await page.waitForFunction(() => [...document.querySelectorAll('video')].some(v => v.videoWidth > 0 && v.currentTime > 0.3), null, { timeout: 45000 })
    } catch { played = false }
    check('the pattern plays in the player (a picture is decoded)', played)
    await shot('5-played')
  } else if (/must be a stream name or an rtsp/.test(said)) {
    // This build does not read ffmpeg:virtual yet (F16 FFIN5): the page shows the server's own refusal.
    console.log('SKIP the pattern is not saved by this build (FFIN5 not merged); the page says: ' + said)
    // The browser notes the refused PUT (400) in its console; the page has said it in words.
    for (let i = errors.length - 1; i >= 0; i--) if (/Failed to load resource.*\b400\b/.test(errors[i])) errors.splice(i, 1)
    check('the page shows the server\'s refusal of the source', /Not saved/.test(said), said)
  } else {
    check('the pattern is saved as a stream through the form', false, said)
  }
  await csp(page)
  await page.goto(server.base + '/add.html')
  await page.waitForSelector('section.finders')

  // The keyboard alone.
  await page.focus('button:has-text("Devices")')
  await page.keyboard.press('Enter')
  await page.waitForFunction(() => document.querySelector('.finder-out table, .finder-out .notice'))
  check('Enter on a finder button runs it', true)

  // A phone's width, dark mode.
  await page.setViewportSize({ width: 390, height: 800 })
  await page.emulateMedia({ colorScheme: 'dark' })
  await page.click('button:has-text("Hardware")')
  await page.waitForSelector('table.finder-table', { timeout: 120000 })
  await shot('6-phone-dark')
  const wide = await page.evaluate(() => [...document.querySelectorAll('body *')].filter(e => e.getBoundingClientRect().right > document.documentElement.clientWidth + 1).slice(0, 5).map(e => e.tagName + '.' + e.className + ' ' + Math.round(e.getBoundingClientRect().right)))
  check('no horizontal overflow at 390 px', !(await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth + 1)), wide.join(' | '))
  await csp(page)

  // The configuration API (F21G3) on the data the page writes.
  const config = (method, name, body, headers = {}) => fetch(`${server.base}/api/v1/config/streams/${name}`, {
    method, headers: { Authorization: 'Bearer ' + TOKEN, ...(body ? { 'Content-Type': 'application/json' } : {}), ...headers }, body: body && JSON.stringify(body),
  })
  const made = await config('PUT', 'shared1', { sources: ['rtsp://viewer:from-json@127.0.0.1:9/a'] })
  const tag = made.headers.get('etag')
  check('a stream is made through the configuration API', made.status === 201 && !!tag, String(made.status))
  await page.goto(server.base + '/add.html')
  await page.waitForSelector('#name')
  await page.fill('#name', 'shared1')
  await page.locator('#sources input').first().fill('rtsp://viewer:from-page@127.0.0.1:9/b')
  await page.click('button:has-text("Add the stream")')
  // The page replaces a stream only once the operator says so.
  await page.click('dialog button:has-text("Replace")')
  await page.waitForSelector('#result .notice')
  check('the form replaces that stream', (await page.locator('#result .notice').first().getAttribute('class')).includes('ok'), (await page.locator('#result').innerText()).replace(/\s+/g, ' ').slice(0, 160))
  const read = await config('GET', 'shared1')
  const body = await read.text()
  check('the API reads what the form wrote, without the password', body.includes('127.0.0.1:9/b') && !body.includes('from-page') && !body.includes('from-json'), body)
  const stale = await config('PATCH', 'shared1', { sources: ['rtsp://127.0.0.1:9/c'] }, { 'If-Match': tag })
  check('a tag read before the form\'s write is refused', stale.status === 412 && stale.headers.get('etag') === read.headers.get('etag'), String(stale.status))
  await page.goto(server.base + '/')
  let listed = true
  try { await page.getByText('shared1', { exact: true }).first().waitFor({ timeout: 15000 }) } catch { listed = false }
  check('the streams page lists it', listed)
  await page.screenshot({ path: `${out}/8-shared.png`, fullPage: true })
  await csp(page)

  // The server where devices are off.
  const off = await open(closed)
  await off.click('button:has-text("Devices")')
  await off.waitForSelector('.finder-out .notice.warn')
  const text = await off.locator('.finder-out').innerText()
  check('a server with allow_devices off names the key (403)', text.includes('ffmpeg.allow_devices'), text.replace(/\s+/g, ' '))
  await sleep(500)
  await off.waitForFunction(() => /^FFmpeg /.test(document.querySelector('.ffmpeg-facts').textContent))
  check('no Files button where the files are not allowed', (await off.locator('button:has-text("Files")').count()) === 0)
  await off.screenshot({ path: `${out}/7-forbidden.png`, fullPage: true })
  await csp(off)

  check('no CSP violation', violations.length === 0, violations.join(' | '))
  check('no console error', errors.length === 0, errors.join(' | '))
  check('no request to another origin', foreign.length === 0, foreign.join(' | '))
} finally {
  await browser.close()
  server.child.kill()
  closed.child.kill()
}
const failed = checks.filter(c => !c.ok).length
console.log(`${checks.length - failed}/${checks.length} checks passed`)
process.exit(failed ? 1 : 0)

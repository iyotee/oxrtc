// The recordings page in a real browser (F19B3): headless Edge through
// Playwright against the real API router and web interface (the
// `recordings_page_stand_in` example: a catalog whose recordings are cut out
// of one real file by a REAL FFmpeg), reading what the page shows, playing a
// recording, seeking, choosing a clip and downloading it, and saving a
// screenshot of every state.
//
//   node scripts/recordings_page_proof.mjs <stand-in exe> <playwright dir> <out dir> <ffmpeg> <ffprobe> <source.mp4>
//
// The playwright dir is a `node_modules/playwright` (openIVR's frontend has one).
// The source is 150 s of 1280x720 H.264 with a keyframe a second and a sound.
import { spawn, spawnSync } from 'node:child_process'
import fs from 'node:fs'
import { createRequire } from 'node:module'

const [exe, playwrightDir, out, ffmpeg, ffprobe, source] = process.argv.slice(2)
if (!source) throw new Error('usage: recordings_page_proof.mjs <exe> <playwright dir> <out dir> <ffmpeg> <ffprobe> <source>')
const { chromium } = createRequire(import.meta.url)(playwrightDir)
fs.mkdirSync(out, { recursive: true })
const sleep = ms => new Promise(r => setTimeout(r, ms))
const TOKEN = 'proof-token-' + Math.random().toString(16).slice(2)
const checks = []
const check = (name, ok, detail = '') => { checks.push({ name, ok }); console.log((ok ? 'PASS ' : 'FAIL ') + name + (detail ? ' - ' + detail : '')) }

const server = spawn(exe, [TOKEN, ffmpeg, source], { stdio: ['pipe', 'pipe', 'inherit'] })
let epoch = 0
const base = await new Promise((resolve, reject) => {
  let text = ''
  server.stdout.on('data', c => { text += c; const m = /listening (\S+)/.exec(text); const e = /epoch (\d+)/.exec(text); if (m && e) { epoch = Number(e[1]); resolve('http://' + m[1]) } })
  server.on('exit', code => reject(new Error('stand-in exited ' + code)))
  setTimeout(() => reject(new Error('stand-in did not start')), 60000)
})

const browser = await chromium.launch({ channel: 'msedge', headless: true, args: ['--autoplay-policy=no-user-gesture-required'] })
const errors = []
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 1000 }, acceptDownloads: true })
  const page = await context.newPage()
  page.on('console', m => { if (m.type() === 'error') errors.push(m.text()) })
  page.on('pageerror', e => errors.push(String(e)))
  page.on('response', r => { if (r.status() >= 400) errors.push('HTTP ' + r.status() + ' ' + r.url().replace(base, '').slice(0, 90)) })
  const shot = name => page.screenshot({ path: `${out}/${name}.png`, fullPage: true })
  const video = () => page.evaluate(() => { const v = document.querySelector('video'); return { t: v.currentTime, w: v.videoWidth, h: v.videoHeight, paused: v.paused, src: v.getAttribute('src') || '', rate: v.playbackRate } })
  const srcStart = async () => new URL((await video()).src, base + '/').searchParams.get('start')
  const clock = () => page.locator('.rec-clock').innerText()
  const spans = () => page.locator('svg.timeline rect.span')

  // The token-only login, then the page.
  await page.goto(base + '/recordings.html')
  await page.waitForURL(/login\.html/)
  await page.fill('#token', TOKEN)
  await page.click('#submit')
  await page.waitForURL(url => url.pathname.endsWith('/recordings.html'))
  check('token-only login lands on the recordings page', (await page.locator('h1').textContent()) === 'Recordings')
  check('the menu links to the page and marks it', (await page.locator('header.top nav a[aria-current="page"]').textContent()) === 'Recordings')
  await page.waitForSelector('svg.timeline rect.span')

  // The stream picker: four streams, the one recording now chosen, a name with markup as text.
  const options = await page.locator('#stream option').allInnerTexts()
  check('the picker lists the four streams', options.length === 4, JSON.stringify(options))
  check('the stream recording now is chosen and marked', (await page.locator('#stream').inputValue()) === 'porch' && options.some(o => o === 'porch (recording)'))
  check('the state line says recording now, the files and the size', /recording now/.test(await page.locator('.rec-state').innerText()) && /2 files/.test(await page.locator('.rec-state').innerText()), (await page.locator('.rec-state').innerText()).replace(/\s+/g, ' '))
  check('a name holding markup is listed as text', options.some(o => o.includes('<img src=x') && o.includes('<b>bold</b>')) && (await page.locator('#stream img, main img').count()) === 0)

  // The timeline: two spans with a gap, the now marker.
  const bars = await spans().evaluateAll(list => list.map(r => ({ x: Number(r.getAttribute('x')), w: Number(r.getAttribute('width')) })))
  check('two spans with a gap between them', bars.length === 2 && bars[1].x - (bars[0].x + bars[0].w) > 20, JSON.stringify(bars))
  check('the first span is half the second (50 s and 100 s)', Math.abs(bars[1].w / bars[0].w - 2) < 0.1, String(bars[1].w / bars[0].w))
  check('a now marker is drawn', (await page.locator('svg.timeline .now line').count()) === 1)
  await shot('1-timeline')

  // Click in the second span: it plays the real media, 1280x720, and the clock follows.
  const second = await spans().nth(1).boundingBox()
  await page.mouse.click(second.x + second.width * 0.4, second.y + second.height / 2)
  await page.waitForFunction(() => { const v = document.querySelector('video'); return v && v.currentTime > 2 && v.videoWidth > 0 }, null, { timeout: 30000 })
  let v = await video()
  check('the recording plays at 1280x720', v.w === 1280 && v.h === 720 && !v.paused, JSON.stringify(v))
  const asked = (new Date(await srcStart()).getTime() - (epoch - 120000)) / 1000
  check('a click at 40 % of the span asks for 40 s into it (+/- 1 s)', Math.abs(asked - 40) < 1.2, 'asked ' + asked.toFixed(2) + ' s into the span')
  const c1 = await clock()
  await sleep(2500)
  const c2 = await clock()
  const v2 = await video()
  check('the clock follows the picture', c1 !== c2 && v2.t > v.t + 1.5, c1 + ' -> ' + c2 + ', video ' + v.t.toFixed(2) + ' -> ' + v2.t.toFixed(2))
  check('a cursor is drawn on the timeline', (await page.locator('svg.timeline .cursor line').count()) === 1)
  await shot('2-playing')

  // Seek: a click earlier in the span asks again and playing resumes there.
  await page.mouse.click(second.x + second.width * 0.1, second.y + second.height / 2)
  await page.waitForFunction(() => document.querySelector('video').currentTime > 1.5, null, { timeout: 30000 })
  const back = (new Date(await srcStart()).getTime() - (epoch - 120000)) / 1000
  check('seeking back asks for 10 s into the span and plays on', Math.abs(back - 10) < 1.2 && (await video()).w === 1280, 'asked ' + back.toFixed(2))

  // Pause and resume.
  await page.click('.rec-player button.primary')
  await sleep(300)
  const paused = (await video()).paused
  const held = (await video()).t
  await sleep(1200)
  check('Pause holds the picture', paused && Math.abs((await video()).t - held) < 0.05)
  await page.click('.rec-player button.primary')
  await sleep(1500)
  check('Resume plays on', (await video()).t > held + 0.8)

  // A click in the gap plays from the next recorded instant and says so.
  await page.mouse.click(bars[0].x + bars[0].w + 40 + (await page.locator('svg.timeline').boundingBox()).x, second.y + second.height / 2)
  await page.waitForSelector('#toasts .toast.warn')
  const toast = await page.locator('#toasts .toast.warn').first().innerText()
  check('a click in a gap says nothing is recorded there and plays on from the next span', /Nothing is recorded at/.test(toast) && /playing from/.test(toast), toast)
  await shot('3-gap')

  // The keyboard: arrows move the cursor without playing, Enter plays.
  await page.locator('svg.timeline').focus()
  const before = await clock()
  await page.keyboard.press('ArrowRight')
  await page.keyboard.press('ArrowRight')
  check('the arrow keys move the cursor', (await clock()) !== before)
  await page.keyboard.press('Enter')
  await page.waitForFunction(() => document.querySelector('video').currentTime > 1, null, { timeout: 30000 })
  check('Enter plays from the cursor', (await video()).w === 1280)

  // Zoom by the wheel around the pointer; the span under it gets wider.
  const first = await spans().first().boundingBox()
  await page.mouse.move(first.x + first.width / 2, first.y + 20)
  await page.mouse.wheel(0, -300)
  await sleep(300)
  const widened = (await spans().first().boundingBox()).width
  check('the wheel zooms in around the pointer: a span gets wider', widened > first.width * 1.15, first.width.toFixed(0) + ' -> ' + widened.toFixed(0))
  await page.click('text=Fit to the recordings')

  // A clip: drag on the timeline across part of the second span.
  const s2 = await spans().nth(1).boundingBox()
  await page.mouse.move(s2.x + s2.width * 0.3, s2.y + 20)
  await page.mouse.down()
  await page.mouse.move(s2.x + s2.width * 0.5, s2.y + 20, { steps: 8 })
  await page.mouse.up()
  await page.waitForSelector('.rec-clip dl')
  const clipText = await page.locator('.rec-clip dl').innerText()
  const lengthText = (await page.locator('.rec-clip dd').nth(2).innerText())
  check('a drag chooses a clip of about 20 s', /(1[89]|2[0-2]) s/.test(lengthText), clipText.replace(/\s+/g, ' '))
  check('two handles are drawn, focusable, and named', (await page.locator('svg.timeline rect.handle[role="slider"]').count()) === 2 && (await page.locator('svg.timeline rect.handle[aria-label="Clip end"]').count()) === 1)
  await shot('4-clip')

  // The end handle moves by the keyboard: three arrows, three seconds more.
  const lenBefore = Number(/(\d+) s/.exec(lengthText)[1])
  await page.locator('svg.timeline rect.handle[aria-label="Clip end"]').focus()
  for (let i = 0; i < 3; i++) await page.keyboard.press('ArrowRight')
  const lenAfter = Number(/(\d+) s/.exec(await page.locator('.rec-clip dd').nth(2).innerText())[1])
  check('the end handle grows the clip by a second a key', lenAfter - lenBefore === 3, lenBefore + ' -> ' + lenAfter)

  // The download: a real file of the length asked, that decodes.
  const href = await page.locator('.rec-clip a.button.primary').getAttribute('href')
  const want = Number(new URL(href, base + '/').searchParams.get('duration'))
  const [download] = await Promise.all([page.waitForEvent('download'), page.click('.rec-clip a.button.primary')])
  const file = `${out}/clip.mp4`
  await download.saveAs(file)
  check('the download is named by the stream and the time', /^porch_\d{8}-\d{6}\.mp4$/.test(download.suggestedFilename()), download.suggestedFilename())
  const probe = JSON.parse(spawnSync(ffprobe, ['-v', 'error', '-show_entries', 'format=duration:stream=codec_name,width,height', '-of', 'json', file], { encoding: 'utf8' }).stdout)
  const got = Number(probe.format.duration)
  check('the file lasts what was asked (+/- 1.2 s)', Math.abs(got - want) < 1.2, got.toFixed(2) + ' s for ' + want + ' s')
  check('the file is 1280x720 H.264', probe.streams.some(s => s.codec_name === 'h264' && s.width === 1280 && s.height === 720))
  const decode = spawnSync(ffmpeg, ['-v', 'error', '-xerror', '-i', file, '-f', 'null', '-'], { encoding: 'utf8' })
  check('the file decodes to its end', decode.status === 0, decode.stderr.slice(0, 200))

  // Play the clip: it stops at its end.
  await page.click('text=Play the clip')
  await page.waitForFunction(() => document.querySelector('video').currentTime > 1, null, { timeout: 30000 })
  check('Play the clip plays', (await video()).w === 1280)

  // Days: yesterday holds nothing for porch and says so; the stream with a recording a day ago is found by its picker.
  await page.click('text=Previous day')
  await page.waitForFunction(() => document.querySelector('svg.timeline .rec-empty'))
  check('a day with no recording says so on the timeline', /Nothing is recorded on \d{4}-\d\d-\d\d/.test(await page.locator('svg.timeline .rec-empty').innerHTML() + await page.locator('svg.timeline .rec-empty').textContent()))
  check('the page keeps the stream and day in its address', /src=porch&day=\d{4}-\d\d-\d\d/.test(page.url()), page.url())
  await shot('5-empty-day')
  await page.selectOption('#stream', 'barn')
  await page.waitForSelector('svg.timeline rect.span')
  check('choosing a stream goes to the day of its last recording', (await spans().count()) === 1)
  await page.click('.rec-bar >> text=Today')

  // A name with a slash plays: encoded in the request, the file named without it.
  await page.selectOption('#stream', 'yard/north.cam-1_b')
  await page.waitForSelector('svg.timeline rect.span')
  await page.locator('svg.timeline').click({ position: { x: 600, y: 30 } })
  await page.waitForFunction(() => document.querySelector('video').currentTime > 1, null, { timeout: 30000 })
  check('a name with a slash is encoded in the request and plays', (await video()).src.includes('src=yard%2Fnorth.cam-1_b') && (await video()).w === 1280, (await video()).src.slice(0, 70))

  // The stream whose name holds markup (a real store never lists one): text in the picker, the server's refusal shown as text.
  await page.selectOption('#stream', { index: 0 })
  await page.waitForSelector('#toasts .toast.bad')
  const refusal = await page.locator('#toasts .toast.bad').first().innerText()
  check('the server\'s refusal of the name is shown, as text', /invalid path name/.test(refusal) && refusal.includes('<img src=x'), refusal.slice(0, 90))
  check('the markup in a stream name does not run', (await page.title()) === 'Recordings - oxrtc' && (await page.locator('img[src="x"]').count()) === 0)
  await shot('6-hostile-name')
  // The server's 400 for that name is the one console line this run expects.
  for (let i = errors.length - 1; i >= 0; i--) if (/status of 400|HTTP 400/.test(errors[i])) errors.splice(i, 1)

  // Phone width and dark mode.
  await page.selectOption('#stream', 'porch')
  await page.setViewportSize({ width: 390, height: 900 })
  await page.emulateMedia({ colorScheme: 'dark' })
  await sleep(600)
  await shot('7-phone-dark')
  const wide = await page.evaluate(() => [...document.querySelectorAll('body *')].filter(e => e.getBoundingClientRect().right > document.documentElement.clientWidth + 1 && !e.closest('svg')).slice(0, 5).map(e => e.tagName + '.' + e.className + ' ' + Math.round(e.getBoundingClientRect().right)))
  check('no horizontal overflow at 390 px', !(await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth + 1)), JSON.stringify(wide))

  check('no console error', errors.length === 0, errors.join(' | '))
} finally {
  await browser.close()
  server.stdin.end()
  await sleep(300)
  server.kill()
}
const failed = checks.filter(c => !c.ok).length
console.log(`${checks.length - failed}/${checks.length} checks passed`)
process.exit(failed ? 1 : 0)

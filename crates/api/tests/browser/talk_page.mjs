// The player's Talk control and webrtc.html's two-way audio in a real browser
// (headless Edge, a file for its microphone), against a real oxrtc and a
// speaker camera (bench/cams/speaker.py), with go2rtc 1.9.15's own page beside
// it on the same cameras:
//
//   node talk_page.mjs <oxrtc.exe> <go2rtc.exe> <ffmpeg.exe> [outdir]
//
// The microphone plays a file once: 1.5 s of silence, then 4 s of tones that
// hop every 250 ms (the browser's own noise suppression takes a steady tone
// for noise and fades it: measured, -11 to -35 dBFS in four seconds).
// What the camera recorded is measured from its WAV and its packets. Prints one
// JSON object; exits 0 when every check held. Python: OXRTC_PYTHON (default
// `python`).
import { execFileSync, spawn } from 'node:child_process'
import { createRequire } from 'node:module'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { freePort } from './whip_servers.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const bench = join(here, '..', '..', '..', '..', 'bench')
const from =
  process.env.OXRTC_PLAYWRIGHT_FROM ||
  Array.from({ length: 6 }, (_, i) => join(here, ...Array(i + 1).fill('..'), 'openIVR', 'frontend', 'package.json')).find(existsSync)
const { chromium } = createRequire(from)('playwright')
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const [oxrtcExe, go2rtcExe, ffmpegExe, outArg] = process.argv.slice(2)
if (!oxrtcExe || !go2rtcExe || !ffmpegExe) {
  console.error('usage: node talk_page.mjs <oxrtc.exe> <go2rtc.exe> <ffmpeg.exe> [outdir]')
  process.exit(2)
}
const python = process.env.OXRTC_PYTHON || 'python'
const out = outArg || mkdtempSync(join(tmpdir(), 'talk-page-'))
mkdirSync(out, { recursive: true })
const rows = { checks: [], measured: {}, screenshots: [] }
const check = (name, ok, detail) => {
  console.error(`${ok ? 'ok  ' : 'FAIL'} ${name}${detail ? ' - ' + detail : ''}`)
  rows.checks.push({ name, ok: !!ok, detail })
  if (!ok) process.exitCode = 1
}
const getJson = async (url) => (await fetch(url, { signal: AbortSignal.timeout(8000) })).json()
async function until(what, ms = 10000) {
  const end = Date.now() + ms
  for (;;) {
    let value
    try { value = await what() } catch (_) { value = null }
    if (value || Date.now() > end) return value
    await sleep(100)
  }
}
const children = []
const browsers = []

const HOPS = Array.from({ length: 7 }, (_, i) => 400 + 150 * i)
const wav = join(out, 'tone.wav')
execFileSync(ffmpegExe, ['-v', 'error', '-y', '-f', 'lavfi', '-i',
  "aevalsrc='if(between(t\\,1.5\\,5.5)\\, 0.4*sin(2*PI*t*(400+150*mod(floor(4*t)\\,7)))\\, 0)':s=48000:d=12", '-ac', '1', '-c:a', 'pcm_s16le', wav])

/**
 * What a recorded talk holds: the seconds from its first sound to its last, and
 * the share of its 50 ms windows of sound whose frequency is one of the file's.
 */
function heard(file) {
  const data = readFileSync(file)
  const rate = data.readUInt32LE(24)
  const at = data.indexOf('data') + 8
  const samples = new Int16Array(data.buffer.slice(data.byteOffset + at, data.byteOffset + at + ((data.length - at) & ~1)))
  const win = Math.round(rate / 20)
  let first = -1
  let last = -1
  let loud = 0
  let right = 0
  for (let i = 0, n = 0; i + win <= samples.length; i += win, n++) {
    let sum = 0
    let crossings = 0
    for (let j = i; j < i + win; j++) {
      sum += samples[j] * samples[j]
      if (j > i && (samples[j - 1] < 0) !== (samples[j] < 0)) crossings++
    }
    if (Math.sqrt(sum / win) < 32768 * 0.006) continue
    if (first < 0) first = n
    last = n
    loud++
    const freq = crossings / 2 / (win / rate)
    if (HOPS.some((hop) => Math.abs(freq - hop) <= hop * 0.08)) right++
  }
  return { seconds: first < 0 ? 0 : (last - first + 1) * (win / rate), right: loud ? right / loud : 0 }
}

/** A speaker camera in a process of its own; `POST /flush` writes what it heard. */
async function camera(name, extra = []) {
  const dir = join(out, name)
  mkdirSync(dir, { recursive: true })
  const child = spawn(python, [join(bench, 'cams', 'speaker.py'), '--ffmpeg', ffmpegExe, '--out-dir', dir, ...extra], { stdio: ['ignore', 'pipe', 'inherit'] })
  children.push(child)
  let said = ''
  child.stdout.on('data', (b) => { said += b })
  const ready = await until(() => said.includes('\n') && JSON.parse(said.split('\n')[0]), 30000)
  if (!ready) throw new Error('the camera ' + name + ' did not start')
  const control = `http://127.0.0.1:${ready.control_port}`
  return {
    url: ready.url,
    status: () => getJson(control + '/status'),
    reset: () => fetch(control + '/reset', { method: 'POST' }),
    /** The talks recorded so far, measured. */
    async talks() {
      await fetch(control + '/flush', { method: 'POST' })
      const talks = JSON.parse(execFileSync(python, [join(bench, 'speaker_analysis.py'), join(dir, 'capture.json')], { encoding: 'utf8' }))
      return talks.map((talk) => {
        const file = join(dir, `talk-${talk.talk}.wav`)
        return { ...talk, heard: existsSync(file) ? heard(file) : { seconds: 0, right: 0 } }
      })
    },
    /** The talks the camera has, and whether each was closed. */
    ended: async () => (await getJson(control + '/capture')).talks.map((t) => !!t.end_reason),
    stop: () => fetch(control + '/stop', { method: 'POST' }).catch(() => {}),
  }
}

const speaker = await camera('speaker')
const mute = await camera('mute', ['--backchannel', 'ignore'])

/** A server under test on free ports, its two streams the two cameras. */
async function server(kind, more = '') {
  const ports = { api: await freePort(), rtsp: await freePort(), webrtc: await freePort() }
  const dir = mkdtempSync(join(tmpdir(), `talk-${kind}-`))
  const file = join(dir, 'server.yaml')
  const api = kind === 'oxrtc' ? `  allow_unauthenticated: true\n${more}` : ''
  writeFileSync(file,
    `api:\n  listen: "127.0.0.1:${ports.api}"\n${api}rtsp:\n  listen: "127.0.0.1:${ports.rtsp}"\nwebrtc:\n  listen: "127.0.0.1:${ports.webrtc}"\n` +
    `streams:\n  cam: ${speaker.url}\n  nospeaker: ${mute.url}\n`)
  const child = spawn(kind === 'oxrtc' ? oxrtcExe : go2rtcExe, ['-c', file], { cwd: dir, stdio: 'ignore' })
  children.push(child)
  const base = `http://127.0.0.1:${ports.api}`
  if (!await until(async () => (await fetch(base + '/api')).ok, 15000)) throw new Error(kind + ' did not start')
  return { base, port: ports.api }
}

const channel = process.env.OXRTC_BROWSER_CHANNEL === 'chromium' ? undefined : process.env.OXRTC_BROWSER_CHANNEL || 'msedge'
const flags = ['--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required', '--host-resolver-rules=MAP insecure.test 127.0.0.1']
async function launch(allowed) {
  const args = [...flags, `--use-file-for-fake-audio-capture=${wav}%noloop`]
  if (allowed) args.push('--use-fake-ui-for-media-stream')
  const browser = await chromium.launch({ channel, headless: true, args })
  browsers.push(browser)
  const context = await browser.newContext({ permissions: allowed ? ['microphone'] : [], viewport: { width: 1000, height: 820 } })
  // What each page opened, for the checks: its peer connections and its microphone tracks.
  await context.addInitScript(() => {
    window.__pcs = []
    window.__tracks = []
    const PC = window.RTCPeerConnection
    window.RTCPeerConnection = new Proxy(PC, { construct(target, args) { const pc = new target(...args); window.__pcs.push(pc); return pc } })
    const media = navigator.mediaDevices
    if (media && media.getUserMedia) {
      const ask = media.getUserMedia.bind(media)
      media.getUserMedia = async (constraints) => {
        const stream = await ask(constraints)
        window.__tracks.push(...stream.getAudioTracks())
        return stream
      }
    }
  })
  return context
}

const context = await launch(true)
async function open(ctx, url) {
  const page = await ctx.newPage()
  const errors = []
  page.on('pageerror', (e) => errors.push(e.message))
  await page.goto(url, { waitUntil: 'domcontentloaded' })
  return { page, errors }
}
const shot = async (page, name) => {
  await page.screenshot({ path: join(out, name) })
  rows.screenshots.push(name)
}
const consumers = async (base, stream) => ((await getJson(base + '/api/streams'))[stream] || {}).consumers || []
const talking = async (base, stream) => (await consumers(base, stream)).filter((c) => String(c.format_name || '').startsWith('talk'))
const row = (page) => page.evaluate(() => { const r = document.querySelector('.talk-row'); return r && !r.hidden ? { state: r.dataset.talk, text: r.querySelector('.talk-line').textContent } : null })
const playing = (page) => until(() => page.evaluate(() => document.querySelector('figure.player')?.dataset.state === 'playing'), 15000)
const liveTracks = (page) => page.evaluate(() => window.__tracks.filter((t) => t.readyState === 'live').length)
const toneSeconds = (talk) => (talk.heard ? talk.heard.seconds : 0)
/** Waits for every talk the camera recorded to have been closed (the viewer's own session stays). */
const hungUp = async (cam) => until(async () => { const ended = await cam.ended(); return ended.length > 0 && ended.every(Boolean) }, 15000)

const ox = await server('oxrtc')

// 1. The player: a click talks, a click stops; the picture is not touched.
{
  await speaker.reset()
  const { page, errors } = await open(context, `${ox.base}/stream.html?src=cam&mode=webrtc`)
  check('player: the picture plays', await playing(page))
  const before = await page.evaluate(() => ({ pcs: window.__pcs.length, asked: window.__tracks.length }))
  check('player: no microphone is asked for before a press', before.asked === 0, JSON.stringify(before))
  const started = Date.now()
  await page.locator('button.talk').click()
  check('player: the line says it talks', await until(async () => (await row(page))?.state === 'active'), JSON.stringify(await row(page)))
  rows.measured.click_to_active_ms = Date.now() - started
  let meter = 0
  for (let i = 0; i < 70; i++) {
    meter = Math.max(meter, await page.evaluate(() => document.querySelector('.talk-row meter').value))
    await sleep(100)
  }
  check('player: the meter moved', meter > 0.3, meter.toFixed(2))
  const listed = await talking(ox.base, 'cam')
  check('player: /api/streams lists the talk consumer', listed.length === 1 && listed[0].format_name === 'talk/webrtc', JSON.stringify(listed.map((c) => c.format_name)))
  await shot(page, 'talking.png')
  await page.locator('button.talk').click()
  check('player: a second click stops', (await row(page))?.state === 'off', JSON.stringify(await row(page)))
  check('player: the microphone is let go', await liveTracks(page) === 0)
  check('player: the talk consumer leaves', await until(async () => (await talking(ox.base, 'cam')).length === 0, 5000))
  check('player: the camera session is closed', await hungUp(speaker), JSON.stringify(await speaker.status()))
  const after = await page.evaluate(() => ({ pcs: window.__pcs.length, state: document.querySelector('figure.player').dataset.state, viewer: window.__pcs[0].connectionState }))
  check('player: the viewing connection was left alone', after.pcs === before.pcs + 1 && after.state === 'playing' && after.viewer === 'connected', JSON.stringify(after))
  const talks = await speaker.talks()
  const talk = talks[talks.length - 1] || {}
  rows.measured.player_click = { format: talk.format, packets: talk.packets, loss: talk.loss, heard: talk.heard, jitter: talk.jitter }
  check('player: the camera heard the file\'s frequencies', talk.heard && talk.heard.right >= 0.8, JSON.stringify(talk.heard))
  check('player: the camera got the tone as A-law', talk.format && /pcma/i.test(talk.format), JSON.stringify(talk.format))
  check('player: the tone lasted the file\'s 4 s within 5 %', Math.abs(toneSeconds(talk) - 4) <= 0.2, toneSeconds(talk).toFixed(3))

  // 2. Held: push-to-talk.
  await speaker.reset()
  const box = await page.locator('button.talk').boundingBox()
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2)
  await page.mouse.down()
  await until(async () => (await row(page))?.state === 'active')
  await sleep(2000)
  check('push-to-talk: active while held', (await row(page))?.state === 'active')
  await page.mouse.up()
  check('push-to-talk: the release stops', (await row(page))?.state === 'off', JSON.stringify(await row(page)))
  await hungUp(speaker)
  const held = await speaker.talks()
  rows.measured.push_to_talk_packets = held.map((t) => t.packets)
  check('push-to-talk: the camera heard it', held.length === 1 && held[0].packets > 50, JSON.stringify(rows.measured.push_to_talk_packets))

  // 3. Space: held it talks, tapped it leaves nothing open.
  await speaker.reset()
  await page.evaluate(() => document.activeElement && document.activeElement.blur())
  await page.keyboard.down('Space')
  check('space: held, it talks', await until(async () => (await row(page))?.state === 'active'), JSON.stringify(await row(page)))
  await sleep(1500)
  await page.keyboard.up('Space')
  check('space: released, it stops', (await row(page))?.state === 'off')
  await hungUp(speaker)
  check('space: the camera heard it', (await speaker.talks()).length === 1)
  await page.keyboard.press('Space')
  await sleep(1200)
  check('space: a tap leaves no microphone open', (await row(page))?.state === 'off' && await liveTracks(page) === 0, JSON.stringify(await row(page)))

  // 4. The keyboard on the button: Enter toggles.
  await page.locator('button.talk').focus()
  await page.keyboard.press('Enter')
  check('keyboard: Enter starts', await until(async () => (await row(page))?.state === 'active'))
  await page.keyboard.press('Enter')
  check('keyboard: Enter stops', (await row(page))?.state === 'off')
  await hungUp(speaker)

  // 5. The page closed in the middle of a sentence.
  await page.locator('button.talk').click()
  await until(async () => (await row(page))?.state === 'active')
  await sleep(500)
  const closed = Date.now()
  await page.close()
  check('page closed: the talk consumer leaves', await until(async () => (await talking(ox.base, 'cam')).length === 0, 5000))
  check('page closed: the camera session is closed', await hungUp(speaker))
  rows.measured.page_close_to_camera_closed_ms = Date.now() - closed
  check('page closed: no consumer is left', await until(async () => (await consumers(ox.base, 'cam')).length === 0, 10000), JSON.stringify(await consumers(ox.base, 'cam')))
  check('player: no script error', errors.length === 0, errors.join('; '))
}

// 6. The player watching over MSE talks as well.
{
  await speaker.reset()
  const { page } = await open(context, `${ox.base}/stream.html?src=cam&mode=mse`)
  check('mse: the picture plays', await playing(page))
  await page.locator('button.talk').click()
  check('mse: talks', await until(async () => (await row(page))?.state === 'active'), JSON.stringify(await row(page)))
  await sleep(1000)
  await page.locator('button.talk').click()
  await page.close()
  await hungUp(speaker)
}

// 7. go2rtc's page names on webrtc.html: one connection, the microphone beside the picture.
async function magic(pages, name, seconds) {
  await speaker.reset()
  const { page, errors } = await open(context, `${pages.base}/webrtc.html?src=cam&media=video+audio+microphone`)
  const picture = await until(() => page.evaluate(() => document.querySelector('video').videoWidth > 0), 15000)
  await sleep(seconds * 1000)
  const pcs = await page.evaluate(() => window.__pcs.length)
  await shot(page, `${name}-magic.png`)
  await page.close()
  await hungUp(speaker)
  const talks = await speaker.talks()
  const talk = talks[talks.length - 1] || {}
  rows.measured[name + '_magic'] = { picture: !!picture, talks: talks.length, format: talk.format, packets: talk.packets, tone_s: toneSeconds(talk), right: talk.heard && talk.heard.right, pcs, errors }
  return rows.measured[name + '_magic']
}
{
  const mine = await magic(ox, 'oxrtc', 8)
  check('webrtc.html: the picture and the talk on one connection', mine.picture && mine.pcs === 1 && mine.talks === 1, JSON.stringify(mine))
  check('webrtc.html: the tone lasted 4 s within 5 %', Math.abs(mine.tone_s - 4) <= 0.2, mine.tone_s.toFixed(3))
  const go2 = await server('go2rtc')
  await magic(go2, 'go2rtc', 8)
}

// 8. What each page says when it cannot talk.
async function refused(name, ctx, url, press) {
  const { page, errors } = await open(ctx, url)
  await sleep(1500)
  if (press) await page.locator('button.talk').click()
  await sleep(2500)
  const said = press
    ? (await row(page))?.text
    : await page.evaluate(() => { const n = document.getElementById('notice'); return n && !n.hidden ? n.textContent.trim() : '' })
  const live = await liveTracks(page)
  await shot(page, name + '.png')
  await page.close()
  return { said: said || '', live, errors }
}
{
  const denied = await launch(false)
  const insecure = `http://insecure.test:${ox.port}`
  let r = await refused('insecure', context, `${insecure}/stream.html?src=cam`, true)
  rows.measured.said_insecure = r.said
  check('insecure origin: the player says which addresses work', /secure page/.test(r.said) && /localhost/.test(r.said) && /127\.0\.0\.1/.test(r.said) && /https/.test(r.said), r.said)
  r = await refused('denied', denied, `${ox.base}/stream.html?src=cam`, true)
  rows.measured.said_denied = r.said
  check('permission denied: the player says so', /did not allow the microphone/.test(r.said), r.said)
  r = await refused('nospeaker', context, `${ox.base}/stream.html?src=nospeaker`, true)
  rows.measured.said_nospeaker = r.said
  check('no speaker: the player gives the server\'s reason and lets the microphone go', /Talk is not possible: no speaker/.test(r.said) && r.live === 0, r.said)
  const off = await server('oxrtc', '  allow_talk: false\n')
  r = await refused('turned-off', context, `${off.base}/stream.html?src=cam`, true)
  rows.measured.said_off = r.said
  check('api.allow_talk false: the player names the key and asks for no microphone', /api\.allow_talk/.test(r.said) && r.live === 0, r.said)
  r = await refused('magic-denied', denied, `${ox.base}/webrtc.html?src=cam&media=video+audio+microphone`, false)
  rows.measured.said_magic_denied = r.said
  check('webrtc.html: permission denied is said, the watching goes on', /did not allow the microphone/.test(r.said), r.said)
  r = await refused('magic-insecure', context, `${insecure}/webrtc.html?src=cam&media=video+audio+microphone`, false)
  rows.measured.said_magic_insecure = r.said
  check('webrtc.html: an insecure origin is said, the watching goes on', /secure page/.test(r.said), r.said)
  r = await refused('magic-nospeaker', context, `${ox.base}/webrtc.html?src=nospeaker&media=video+audio+microphone`, false)
  rows.measured.said_magic_nospeaker = r.said
  check('webrtc.html: no speaker is said and the microphone let go', /no speaker/.test(r.said) && r.live === 0, r.said)
  const go2 = await server('go2rtc')
  for (const [name, ctx, url] of [
    ['go2rtc-denied', denied, `${go2.base}/webrtc.html?src=cam&media=video+audio+microphone`],
    ['go2rtc-nospeaker', context, `${go2.base}/webrtc.html?src=nospeaker&media=video+audio+microphone`],
    ['go2rtc-insecure', context, `http://insecure.test:${go2.port}/webrtc.html?src=cam&media=video+audio+microphone`],
  ]) {
    const { page } = await open(ctx, url)
    const picture = await until(() => page.evaluate(() => document.querySelector('video')?.videoWidth > 0), 10000)
    await sleep(1500)
    rows.measured[name.replace('-', '_')] = { picture: !!picture, said: (await page.evaluate(() => document.body.innerText)).trim().slice(0, 300) }
    await shot(page, name + '.png')
    await page.close()
  }
}

for (const browser of browsers) await browser.close().catch(() => {})
await speaker.stop()
await mute.stop()
await sleep(500)
for (const child of children) child.kill()
console.log(JSON.stringify(rows, null, 1))
process.exit(process.exitCode || 0)

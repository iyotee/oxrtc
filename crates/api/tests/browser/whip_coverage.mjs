// What the publish page (`/publish.html`) does in each browser this PC has, one
// row per browser, against a reference server's WHIP endpoint until oxrtc takes
// publishers itself (the same proxy as whip_publish_page.mjs: the page is the
// shipped one, served by a real oxrtc, same origin; only its exchange goes on):
//
//   node whip_coverage.mjs <oxrtc.exe> go2rtc   <go2rtc.exe>   [outdir] [browser...]
//   node whip_coverage.mjs <oxrtc.exe> mediamtx <mediamtx.exe> [outdir] [browser...]
//
// Browsers: edge, chromium, firefox, webkit, pixel (a Pixel 7 in Chromium), iphone
// (an iPhone 14 in Chromium: the screen and the touch, not Safari's engine; the
// real one is not on this PC). The per-codec runs and the fallback run need a
// server that takes every codec (mediamtx). Prints one JSON object (a row per
// browser, the checks of each) and exits 0 when no check failed; a browser that is
// not installed is a row that says so.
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
const playwright = createRequire(from)('playwright')
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const [oxrtcExe, kind, refExe, outArg, ...only] = process.argv.slice(2)
if (!oxrtcExe || !['go2rtc', 'mediamtx'].includes(kind) || !refExe) {
  console.error('usage: node whip_coverage.mjs <oxrtc.exe> go2rtc|mediamtx <exe> [outdir] [edge|chromium|firefox|webkit|pixel|iphone ...]')
  process.exit(2)
}
const out = outArg || mkdtempSync(join(tmpdir(), 'whip-cover-'))
mkdirSync(out, { recursive: true })

const BROWSERS = {
  edge: { name: 'Edge', engine: 'chromium', channel: 'msedge' },
  chromium: { name: 'Chromium (Playwright)', engine: 'chromium' },
  firefox: { name: 'Firefox (Playwright)', engine: 'firefox' },
  webkit: { name: 'WebKit (Playwright)', engine: 'webkit' },
  pixel: { name: 'Pixel 7 (emulated, Chromium)', engine: 'chromium', device: 'Pixel 7' },
  iphone: { name: 'iPhone 14 (emulated, Chromium)', engine: 'chromium', device: 'iPhone 14' },
}
const wanted = (only.length ? only : Object.keys(BROWSERS)).filter((id) => BROWSERS[id])

// oxrtc serves the pages; the proxy sends the page's own publish exchange to the reference.
const ports = { api: await freePort(), rtsp: await freePort(), webrtc: await freePort() }
const dir = mkdtempSync(join(tmpdir(), 'whip-oxrtc-'))
writeFileSync(
  join(dir, 'oxrtc.yaml'),
  `api:\n  listen: "127.0.0.1:${ports.api}"\n  username: tester\n  password: pw-for-the-test\nrtsp:\n  listen: "127.0.0.1:${ports.rtsp}"\nwebrtc:\n  listen: "127.0.0.1:${ports.webrtc}"\n`,
)
const oxrtc = spawn(oxrtcExe, ['-config', join(dir, 'oxrtc.yaml')], { cwd: dir, stdio: 'ignore' })
let reference = null
const basic = 'Basic ' + Buffer.from('tester:pw-for-the-test').toString('base64')
const proxy = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://x')
  let target = { port: ports.api, path: req.url, headers: { ...req.headers, authorization: basic } }
  const publish = url.pathname === '/api/webrtc' && (url.searchParams.has('dst') || url.searchParams.has('id'))
  if (reference && (publish || url.pathname.startsWith('/cam/whip'))) {
    let path = req.url
    if (kind === 'mediamtx' && url.pathname === '/api/webrtc' && url.searchParams.has('dst')) path = `/${url.searchParams.get('dst')}/whip`
    target = { port: Number(new URL(reference.base).port), path, headers: { ...req.headers } }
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

const ok = (row, name, pass, detail) => {
  console.error(`${pass ? 'ok  ' : 'FAIL'} [${row.id}] ${name}${detail ? ' - ' + detail : ''}`)
  row.checks.push({ name, ok: !!pass, detail })
  if (!pass) process.exitCode = 1
}
/** A check this run cannot judge (the browser sends no picture in codecs the server takes): said, not failed. */
const skipped = (row, name, why) => { console.error(`skip [${row.id}] ${name} - ${why}`); row.checks.push({ name, ok: null, detail: 'not judged: ' + why }) }
const note = (row, key, value) => { row.measured[key] = value; console.error(`     [${row.id}] ${key}: ${typeof value === 'string' ? value : JSON.stringify(value)}`) }

/** Waits until `fn` (run in the page) is true. */
async function until(page, fn, ms = 20000) {
  const end = Date.now() + ms
  while (Date.now() < end) {
    if (await page.evaluate(fn).catch(() => false)) return true
    await sleep(200)
  }
  return false
}
const stateIs = (page, wanted, ms) => until(page, `document.getElementById('state').textContent === '${wanted}'`, ms)
const numbers = (page) => page.locator('#numbers').innerText().then((t) => t.replace(/\s+/g, ' '))
const rate = (text) => Number((/Picture rate\s+(\d+) kbit/.exec(text) || [])[1] || 0)
const sentCodec = (text) => (/Picture\s+(\S+?)(?:,|\s+Picture rate)/.exec(text) || [])[1] || ''

async function launch(spec, extra = {}) {
  const type = playwright[spec.engine]
  const options = { headless: true }
  if (spec.engine === 'chromium') {
    options.channel = spec.channel
    // Playwright's own Chromium: the build this package expects may not be the one installed; OXRTC_CHROMIUM_EXE names one.
    if (!spec.channel && process.env.OXRTC_CHROMIUM_EXE) options.executablePath = process.env.OXRTC_CHROMIUM_EXE
    options.args = [
      '--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required', '--host-resolver-rules=MAP insecure.test 127.0.0.1',
      '--use-fake-ui-for-media-stream', '--auto-select-desktop-capture-source=Entire screen', '--enable-usermedia-screen-capturing',
      ...(extra.args || []),
    ]
    if (extra.noFakeUi) options.args = options.args.filter((a) => a !== '--use-fake-ui-for-media-stream')
  } else if (spec.engine === 'firefox') {
    options.firefoxUserPrefs = {
      'media.navigator.streams.fake': true,
      'media.navigator.permission.disabled': !extra.noFakeUi,
      'media.peerconnection.ice.loopback': true,
      'media.peerconnection.ice.obfuscate_host_addresses': false,
      'network.dns.localDomains': 'insecure.test',
      'media.getusermedia.screensharing.enabled': true,
      'media.getdisplaymedia.screen.enabled': true,
    }
  }
  return type.launch(options)
}

async function context(browser, spec, extra = {}) {
  const options = { viewport: { width: 1280, height: 900 } }
  if (spec.device) Object.assign(options, playwright.devices[spec.device])
  if (spec.engine === 'chromium' && !extra.noPermissions) options.permissions = ['camera', 'microphone']
  const ctx = await browser.newContext(options)
  for (const script of extra.init || []) await ctx.addInitScript(script)
  return ctx
}

/** Opens the page and waits for its first idle state. */
async function open(ctx, query = 'dst=cam', base = origin) {
  const page = await ctx.newPage()
  page.errors = []
  page.on('pageerror', (e) => page.errors.push(String(e)))
  await page.goto(`${base}/publish.html?${query}`, { waitUntil: 'domcontentloaded' })
  await until(page, `document.getElementById('state').textContent === 'idle'`)
  return page
}

/** One publish: start, wait for `publishing`, let `ms` pass, read the numbers. Leaves the session running. */
async function publish(page, { video = 'camera', audio = 'microphone', vcodec = '', acodec = '', kbps = '' } = {}, ms = 5000) {
  if ((await page.locator('#more').getAttribute('open')) === null) await page.click('#more summary')
  await page.selectOption('#video-source', video)
  await page.selectOption('#audio-source', audio)
  await page.selectOption('#video-codec', vcodec)
  await page.selectOption('#audio-codec', acodec)
  await page.fill('#video-kbps', String(kbps))
  const t0 = Date.now()
  await page.click('#start')
  const up = await stateIs(page, 'publishing', 25000)
  const connectMs = Date.now() - t0
  if (up) await sleep(ms)
  // The numbers come from getStats() a second apart: on a busy PC the codec shows a few seconds late.
  if (up && video !== 'none') for (let i = 0; i < 20 && !/Picture (?!rate)\S+/.test(await numbers(page)); i++) await sleep(500)
  return { up, connectMs, numbers: up ? await numbers(page) : '', message: await page.locator('#message').innerText(), hint: await page.locator('#hint').innerText() }
}

async function stop(page) {
  if (await page.locator('#stop').isEnabled()) await page.click('#stop')
  await stateIs(page, 'stopped', 8000)
  await sleep(600)
}

async function runBrowser(id) {
  const spec = BROWSERS[id]
  const row = { id, name: spec.name, kind, checks: [], measured: {}, screenshots: [] }
  let browser
  try {
    browser = await launch(spec)
  } catch (error) {
    row.notInstalled = String(error.message || error).split('\n')[0]
    note(row, 'launch', 'not run: ' + row.notInstalled)
    return row
  }
  reference = await startReference(kind, refExe)
  try {
    const ctx = await context(browser, spec)
    const page = await open(ctx)
    const report = await page.evaluate(() => OXSelfTest.report())
    note(row, 'browser', report.browser)
    note(row, 'capabilities', { setCodecPreferences: report.setCodecPreferences, setParameters: report.setParameters, replaceTrack: report.replaceTrack,
      getDisplayMedia: report.getDisplayMedia, wakeLock: report.wakeLock, facingMode: report.facingMode, touch: report.touch, devices: report.devices })
    note(row, 'senderVideo', report.videoCodecs.join(', '))
    note(row, 'senderAudio', report.audioCodecs.join(', '))
    const choices = await page.locator('#video-codec option').evaluateAll((o) => o.map((x) => x.textContent))
    note(row, 'pageVideoChoices', choices.join(' | '))
    ok(row, 'the self-test runs and prints', await (async () => {
      await page.click('#selftest summary'); await page.click('#selftest-run')
      return /"setCodecPreferences"/.test(await page.locator('#selftest-out').innerText())
    })())
    await page.screenshot({ path: join(out, `cover-${kind}-${id}-idle.png`) })
    row.screenshots.push(`cover-${kind}-${id}-idle.png`)

    // Automatic codec, no cap, then a cap.
    const first = await publish(page, {}, 9000)
    note(row, 'automatic', { up: first.up, connectMs: first.connectMs, picture: sentCodec(first.numbers), numbers: first.numbers, message: first.message })
    ok(row, 'publishes with the automatic codec', first.up, first.message)
    if (first.up) {
      const listing = await reference.listing()
      ok(row, 'the reference receives media', listing.producers === 1 && listing.bytes > 0, JSON.stringify({ producers: listing.producers, bytes: listing.bytes }))
      await page.screenshot({ path: join(out, `cover-${kind}-${id}-publishing.png`) })
      row.screenshots.push(`cover-${kind}-${id}-publishing.png`)
    }
    await stop(page)
    // A browser that lists H.264 and sends no picture with it (Firefox without OpenH264): the rest runs on VP8 where the server takes it.
    const silent = first.up && rate(first.numbers) === 0
    const vp8 = (await page.locator('#video-codec option').evaluateAll((o) => o.map((x) => x.value))).find((v) => /vp8/i.test(v)) || ''
    const base = silent && kind === 'mediamtx' ? { vcodec: vp8 } : {}
    // go2rtc takes H.264 only: a browser with no H.264 encoder (Firefox without OpenH264) cannot show a picture to it.
    const blind = silent && kind === 'go2rtc'
    const why = 'this browser sends no H.264 here and go2rtc takes only H.264'
    if (silent) {
      note(row, 'h264Silent', true)
      const hint = first.hint || ''
      ok(row, 'a browser that sends no picture is told so on the page', /is not sending one/i.test(hint), hint)
    }
    if (first.up && report.setParameters) {
      const base0 = await publish(page, base, 9000)
      note(row, 'uncappedKbps', rate(base0.numbers))
      await stop(page)
      const uncapped = rate(base0.numbers)
      // A cap that is half of what the browser sent on its own (never over 150): a browser already under 150 shows nothing with 150.
      const cap = Math.max(40, Math.min(150, Math.round(uncapped / 2)))
      const capped = await publish(page, { ...base, kbps: cap }, 8000)
      const kbps = rate(capped.numbers)
      note(row, 'cappedKbps', kbps)
      if (blind) skipped(row, 'a cap lowers the picture rate', why)
      else ok(row, `a ${cap} kbit/s cap lowers the picture rate (setParameters maxBitrate)`, capped.up && kbps > 0 && kbps <= cap * 1.5 + 30 && kbps < uncapped * 0.85, `${uncapped} -> ${kbps} kbit/s`)
      await stop(page)
    }

    // Each codec the page lists, pinned (a server that takes them all).
    if (kind === 'mediamtx') {
      const sent = {}
      for (const choice of await page.locator('#video-codec option').evaluateAll((o) => o.map((x) => [x.value, x.textContent]))) {
        if (!choice[0]) continue
        const run = await publish(page, { vcodec: choice[0], audio: 'none' }, 3500)
        sent[choice[1]] = run.up ? sentCodec(run.numbers) || run.message : 'failed: ' + run.message
        await stop(page)
      }
      note(row, 'videoCodecsSent', sent)
      ok(row, 'every video codec the page lists is the one sent', Object.entries(sent).every(([label, got]) => got.replace(/\W/g, '').toLowerCase() === label.replace(/\W/g, '').toLowerCase()), JSON.stringify(sent))
      const audioSent = {}
      for (const choice of await page.locator('#audio-codec option').evaluateAll((o) => o.map((x) => [x.value, x.textContent]))) {
        if (!choice[0]) continue
        const run = await publish(page, { video: 'none', acodec: choice[0] }, 2500)
        audioSent[choice[1]] = run.up ? ((/Sound\s+(\S+?),/.exec(run.numbers) || [])[1] || run.message) : 'failed: ' + run.message
        await stop(page)
      }
      note(row, 'audioCodecsSent', audioSent)
    }

    // Audio only and video only.
    for (const [label, sources] of [['video only', { ...base, audio: 'none' }], ['audio only', { video: 'none' }]]) {
      const run = await publish(page, sources, 3000)
      const listing = await reference.listing()
      const bytes1 = listing.bytes
      await sleep(1500)
      const bytes2 = (await reference.listing()).bytes
      if (blind && label === 'video only') skipped(row, 'video only publishes', why)
      else ok(row, `${label} publishes and the reference sees one producer`, run.up && listing.producers === 1 && bytes2 > bytes1, `${run.message} ${bytes1}->${bytes2}`)
      await stop(page)
    }

    // The fallback: a browser with no setCodecPreferences (deleted before the page runs) still sends the codec chosen.
    if (kind === 'mediamtx' && report.setCodecPreferences) {
      const bare = await context(browser, spec, { init: ['delete RTCRtpTransceiver.prototype.setCodecPreferences'] })
      const barePage = await open(bare)
      const noneLeft = await barePage.evaluate(() => typeof RTCRtpTransceiver.prototype.setCodecPreferences)
      const vp9 = (await barePage.locator('#video-codec option').evaluateAll((o) => o.map((x) => x.value))).find((v) => /vp9/i.test(v))
      const wantAuto = await publish(barePage, { audio: 'none' }, 3000)
      const wantPinned = vp9 ? (await stop(barePage), await publish(barePage, { audio: 'none', vcodec: vp9 }, 3000)) : null
      note(row, 'withoutSetCodecPreferences', { method: noneLeft, automatic: sentCodec(wantAuto.numbers), pinnedVP9: wantPinned ? sentCodec(wantPinned.numbers) : 'VP9 not offered' })
      ok(row, 'with no setCodecPreferences the m-line reorder sends the codec asked', noneLeft === 'undefined' && wantAuto.up && (!vp9 || sentCodec(wantPinned.numbers) === 'VP9'),
        JSON.stringify(row.measured.withoutSetCodecPreferences))
      await stop(barePage)
      await bare.close()
    }

    // While publishing: mute, a track replaced, a size changed, stop and start again.
    const live = await publish(page, base, 3000)
    if (live.up) {
      let max = 0
      const watch = setInterval(async () => { try { max = Math.max(max, (await reference.listing()).producers) } catch (_) { /* busy */ } }, 400)
      const before = (await reference.listing()).bytes
      await page.click('#mute-video')
      await sleep(3500)
      const luma = await page.evaluate(() => {
        const v = document.getElementById('preview'); const c = document.createElement('canvas'); c.width = 32; c.height = 24
        const g = c.getContext('2d'); g.drawImage(v, 0, 0, 32, 24); const d = g.getImageData(0, 0, 32, 24).data
        let sum = 0; for (let i = 0; i < d.length; i += 4) sum += d[i] + d[i + 1] + d[i + 2]
        return Math.round(sum / (d.length / 4) / 3)
      })
      const after = (await reference.listing()).bytes
      ok(row, 'a muted picture is black and the stream keeps growing', luma < 16 && after > before, `luma ${luma}, bytes ${before}->${after}`)
      await page.click('#mute-video')
      // The size of the picture changes under the session.
      const resized = await page.evaluate(async () => {
        const track = document.getElementById('preview').srcObject.getVideoTracks()[0]
        await track.applyConstraints({ width: { exact: 320 }, height: { exact: 240 } }).catch((e) => String(e))
        return track.getSettings().width + 'x' + track.getSettings().height
      })
      await sleep(3500)
      const resizedNumbers = await numbers(page)
      note(row, 'resizeMidSession', { track: resized, numbers: resizedNumbers })
      if (resized === '320x240') ok(row, 'a size changed mid-session is sent as the new size, one session', /320x240/.test(resizedNumbers) && (await reference.listing()).producers === 1, resizedNumbers)
      else note(row, 'resizeNotTested', 'this browser kept its fake camera at ' + resized + ' after applyConstraints: the browser, not the page')
      // Another picture source in its place, by replaceTrack: the screen where the camera was.
      const hasDisplay = await page.evaluate(() => typeof navigator.mediaDevices.getDisplayMedia === 'function')
      if (hasDisplay) {
        const trackNow = () => page.evaluate(() => { const t = document.getElementById('preview').srcObject.getVideoTracks()[0]; const s = t.getSettings(); return { id: t.id, live: t.readyState === 'live', size: s.width + 'x' + s.height } })
        const cameraTrack = await trackNow()
        await page.selectOption('#video-source', 'screen')
        await sleep(5000)
        const screenTrack = await trackNow()
        const swapped = await numbers(page)
        const hint = await page.locator('#hint').innerText()
        const sourceNow = await page.inputValue('#video-source')
        note(row, 'cameraToScreenMidSession', { numbers: swapped, hint, source: sourceNow, cameraTrack, screenTrack })
        ok(row, 'the camera replaced by the screen mid-session (replaceTrack, no new offer)', sourceNow === 'screen' && screenTrack.live && screenTrack.id !== cameraTrack.id && screenTrack.size !== cameraTrack.size && (await reference.listing()).producers === 1 && !hint, `${swapped} ${hint}`)
        await page.screenshot({ path: join(out, `cover-${kind}-${id}-screen.png`) })
        row.screenshots.push(`cover-${kind}-${id}-screen.png`)
        if (sourceNow === 'screen') { await page.selectOption('#video-source', 'camera'); await sleep(3000) }
      }
      clearInterval(watch)
      await stop(page)
      // Stop, then Start on the same page: DELETE then POST, never two sessions.
      const again = await publish(page, base, 3000)
      ok(row, 'stop and start on the same page: one session, bytes growing', again.up && (await reference.listing()).producers === 1 && max <= 1, `max producers seen ${max}`)
      await stop(page)
    } else ok(row, 'publishes for the mid-session checks', false, live.message)

    // The screen as the only picture (the picker is answered by the flags).
    if (report.getDisplayMedia) {
      const screen = await publish(page, { ...base, video: 'screen', audio: 'none' }, 4000)
      note(row, 'screenShare', { up: screen.up, numbers: screen.numbers, message: screen.message, hint: await page.locator('#hint').innerText() })
      if (blind) skipped(row, 'the screen is published', why)
      else ok(row, 'the screen is published (picker answered by the browser flags)', screen.up && /\d+x\d+/.test(screen.numbers), screen.message)
      await stop(page)
      const loud = await publish(page, { video: 'screen', audio: 'screen' }, 3000)
      note(row, 'screenWithSound', { up: loud.up, message: loud.message })
      await stop(page)
    } else note(row, 'screenShare', 'this browser has no getDisplayMedia')

    // What the page shows when it cannot.
    const bad = await ctx.newPage()
    await bad.goto(`${insecure}/publish.html?dst=cam`, { waitUntil: 'domcontentloaded' })
    await until(bad, `document.getElementById('state').textContent === 'idle'`)
    const notice = await bad.locator('#secure').innerText()
    ok(row, 'an insecure origin: the explanation, no Start', /https, or localhost/.test(notice) && await bad.locator('#start').isDisabled(), notice.slice(0, 90))
    await bad.close()
    const nothing = await open(await context(browser, spec, { init: ['navigator.mediaDevices.getUserMedia = () => Promise.reject(new DOMException("none", "NotFoundError"))'] }))
    await nothing.click('#start')
    await stateIs(nothing, 'failed', 10000)
    ok(row, 'no device: said in plain words', /No camera or microphone was found/.test(await nothing.locator('#message').innerText()), await nothing.locator('#message').innerText())
    const forbidden = await open(await context(browser, spec, { init: ['navigator.mediaDevices.getUserMedia = () => Promise.reject(new DOMException("no", "NotAllowedError"))'] }))
    await forbidden.click('#start')
    await stateIs(forbidden, 'failed', 10000)
    ok(row, 'permission refused: said in plain words', /did not let this page use/.test(await forbidden.locator('#message').innerText()))
    const absent = await page.evaluate(async () => {
      const stream = document.createElement('canvas').captureStream(5)
      const p = new OXWhip.WhipPublisher('api/webrtc?dst=cam', { video: { codec: 'video/Nonexistent' }, reconnect: false })
      try { await p.start(stream); return 'started' } catch (e) { return e.message }
    })
    ok(row, 'a codec the browser cannot send is refused before any offer', /cannot send|nothing to send/.test(absent), absent)
    note(row, 'scriptErrors', page.errors)
    ok(row, 'no script error on the page', page.errors.length === 0, page.errors.join(' | '))
    await ctx.close()
  } catch (error) {
    ok(row, 'the run', false, String((error && error.stack) || error))
  } finally {
    await browser.close().catch(() => {})
    await reference.stop().catch(() => {})
    reference = null
  }
  return row
}

const rows = []
try {
  for (const id of wanted) rows.push(await runBrowser(id))
} finally {
  proxy.close()
  oxrtc.kill()
}
console.log(JSON.stringify({ reference: kind, rows }, null, 1))

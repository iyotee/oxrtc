// WHIP publishers in one headless Edge: the browser as a camera (PW1-PW4, PLAN-F11-WHIP.md WHIPQ1).
//
// Usage: node whip_publisher.mjs <job.json> <out.json>
//
// job.json: { channel, origin, codec ('h264' pins the video codec, anything else leaves the browser's),
//   bitrateKbps, referenceWidth, captureArgs [Chromium switches: the fake camera and microphone files],
//   username?, password? (HTTP Basic for the pages), statusPath, goPath, stopPath,
//   publishers: [{ label, mode: 'whip' | 'page', url, headers, driver?: 'go2rtc' | 'mediamtx', fault?: {at_s, down_s, delete} }] }
//
// `whip`: the bench's own publisher. One page, one camera and one microphone (a single getUserMedia, so
// every publisher shows the same picture at the same instant), one RTCPeerConnection each: the offer is
// POSTed once ICE gathering is done (non-trickle, as the WHEP viewer's), the answer applied, the session
// held until the stop file appears. DELETE of the session resource ends it.
// `page`: the server's own publish page, opened and driven as a person would (go2rtc: webrtc.html with
// the query that starts it; MediaMTX: /<name>/publish, a codec, a bitrate and the publish button).
// Either way whip_hooks.js sits in the page and records the connection; the camera's pictures are read
// from the page's own camera (the emitter's clock).
//
// While it runs it writes `statusPath` (publishers connected, failed, total). Once `goPath` exists the
// faults begin their count from the time written in it. At `stopPath` the sessions end and `out.json` is written.
import { createRequire } from 'node:module'
import { existsSync, readFileSync, renameSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { playwrightFrom } from './playwright_from.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const require = createRequire(playwrightFrom(here))
const { chromium } = require('playwright')

const [jobPath, outPath] = process.argv.slice(2)
const job = JSON.parse(readFileSync(jobPath, 'utf8'))
const frameCodeJs = readFileSync(join(here, 'framecode.js'), 'utf8')
const hooksJs = readFileSync(join(here, 'whip_hooks.js'), 'utf8')
const sleep = ms => new Promise(r => setTimeout(r, ms))
const wallNow = () => Date.now()

// Runs in the bench's own page: the publishers of the `whip` mode.
const pagePublishers = () => {
  const wall = () => performance.timeOrigin + performance.now()
  const publishers = new Map()
  let mediaPromise = null
  const media = () => (mediaPromise ||= navigator.mediaDevices.getUserMedia({
    video: { width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 25 } },
    audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false },
  }))
  const gather = pc => new Promise(resolve => {
    if (pc.iceGatheringState === 'complete') return resolve()
    const timer = setTimeout(resolve, 2000)
    pc.addEventListener('icegatheringstatechange', () => {
      if (pc.iceGatheringState === 'complete') {
        clearTimeout(timer)
        resolve()
      }
    })
  })
  const shape = location => (!location ? null : /^[a-z]+:\/\//i.test(location) ? 'absolute-url' : location.startsWith('/') ? 'absolute-path' : 'relative')
  const kept = ['location', 'etag', 'id', 'link', 'accept-patch', 'content-type', 'access-control-expose-headers']

  const start = async spec => {
    const pub = publishers.get(spec.label) || { spec, attempts: [], resource: null, pc: null }
    publishers.set(spec.label, pub)
    const began = wall()
    const tracks = (await media()).getTracks()
    const mediaMs = wall() - began
    const pc = new RTCPeerConnection({ iceServers: [] })
    pub.pc = pc
    tracks.forEach(t => pc.addTransceiver(t, { direction: 'sendonly' }))
    await pc.setLocalDescription(await pc.createOffer())
    await gather(pc)
    const attempt = { postAt: wall(), offerAt: pc.__bench.offerAt, mediaMs, gatherMs: wall() - pc.__bench.offerAt }
    pub.attempts.push(attempt)
    try {
      const res = await fetch(spec.url, { method: 'POST', headers: { 'Content-Type': 'application/sdp', ...spec.headers }, body: pc.localDescription.sdp })
      const answer = await res.text()
      attempt.status = res.status
      attempt.answerMs = wall() - attempt.postAt
      attempt.headers = {}
      for (const name of kept) if (res.headers.get(name) !== null) attempt.headers[name] = name === 'location' ? shape(res.headers.get('location')) : 'present'
      if (!res.ok) throw new Error(`${res.status} ${answer.slice(0, 160)}`)
      pub.resource = res.headers.get('location') ? new URL(res.headers.get('location'), spec.url).toString() : null
      await pc.setRemoteDescription({ type: 'answer', sdp: answer })
      await new Promise((resolve, reject) => {
        const give = setTimeout(() => reject(new Error('not connected within 20 s')), 20000)
        const check = () => {
          if (pc.connectionState === 'connected') { clearTimeout(give); resolve() }
          else if (pc.connectionState === 'failed') { clearTimeout(give); reject(new Error('connection failed')) }
        }
        pc.addEventListener('connectionstatechange', check)
        check()
      })
      attempt.connectedAt = pc.__bench.connectedAt
      attempt.connectMs = attempt.connectedAt - attempt.postAt
      return { ok: true, attempt }
    } catch (e) {
      attempt.error = String(e).slice(0, 240)
      return { ok: false, attempt }
    }
  }
  const stop = async (label, del) => {
    const pub = publishers.get(label)
    if (!pub || !pub.pc) return null
    const out = { at: wall() }
    if (del && pub.resource) {
      try {
        out.deleteStatus = (await fetch(pub.resource, { method: 'DELETE', headers: pub.spec.headers })).status
      } catch (e) {
        out.deleteError = String(e).slice(0, 120)
      }
    }
    pub.pc.close()
    pub.pc = null
    return out
  }
  const dump = () => ({ ...globalThis.__benchSnapshot(), publishers: [...publishers.values()].map(p => ({ label: p.spec.label, attempts: p.attempts })) })
  return { start, stop, dump }
}

const driveGo2rtc = async (page, spec) => {
  // go2rtc's page starts by itself: the query names the stream to publish and the devices to publish.
  await page.goto(spec.url)
}

const driveMediamtx = async (page, spec) => {
  await page.goto(spec.url)
  await page.waitForSelector('#publish-button')
  // A device is named by its label, which for the fake camera is the path of its file: the first option that is
  // not "none" or the screen is the camera (and the microphone), the codec is chosen by name.
  const choose = async (selector, wanted) => {
    const options = await page.$$eval(`${selector} option`, list => list.map(o => ({ value: o.value, text: o.textContent })))
    const hit = options.find(o => (wanted ? wanted.test(o.text) || wanted.test(o.value) : !/^(none|screen)$/i.test(o.value)))
    if (!hit) throw new Error(`no ${selector} option for ${wanted || 'a device'}: ${JSON.stringify(options).slice(0, 200)}`)
    await page.selectOption(selector, hit.value)
  }
  await choose('#video-device')
  await choose('#audio-device')
  if (job.codec === 'h264') await choose('#video-codec', /h264/i)
  await page.fill('#video-bitrate', String(job.bitrateKbps || 2500))
  await page.fill('#video-framerate', '25')
  await page.fill('#video-width', '1280')
  await page.fill('#video-height', '720')
  await page.click('#publish-button')
}

const DRIVERS = { go2rtc: driveGo2rtc, mediamtx: driveMediamtx }

const status = { connected: 0, failed: 0, total: job.publishers.length, errors: [], marks: [], pubs: {} }
const writeStatus = () => writeFileSync(job.statusPath, JSON.stringify(status))
const mark = what => { status.marks.push([what, Date.now()]); writeStatus() }


mark('launch')
const browser = await chromium.launch({
  channel: job.channel || 'msedge',
  headless: true,
  args: ['--autoplay-policy=no-user-gesture-required', '--allow-loopback-in-peer-connection',
    '--disable-features=WebRtcHideLocalIpsWithMdns', ...(job.captureArgs || [])],
})
const output = { error: null, publishers: [], pages: [], events: [] }
try {
  const context = await browser.newContext({
    viewport: { width: 1280, height: 720 },
    permissions: ['camera', 'microphone'],
    ...(job.username ? { httpCredentials: { username: job.username, password: job.password } } : {}),
  })
  await context.addInitScript({ content: `globalThis.__benchConfig = ${JSON.stringify({ codec: job.codec, bitrateKbps: job.bitrateKbps, referenceWidth: job.referenceWidth })}` })
  await context.addInitScript({ content: frameCodeJs })
  await context.addInitScript({ content: hooksJs })
  const consoleErrors = []
  const watch = page => page.on('console', m => { if (m.type() === 'error' && consoleErrors.length < 50) consoleErrors.push(m.text().slice(0, 200)) })
  output.launchedAt = wallNow()
  output.ua = null

  mark('context')
  const bench = job.publishers.filter(p => p.mode === 'whip')
  const owned = job.publishers.filter(p => p.mode === 'page')
  const pages = [] // { page, labels }
  const done = (label, ok, why) => {
    if (ok) status.connected += 1
    else {
      status.failed += 1
      status.errors.push(`${label}: ${why}`.slice(0, 200))
    }
    writeStatus()
  }
  let benchPage = null
  if (bench.length) {
    benchPage = await context.newPage()
    watch(benchPage)
    await benchPage.route('**/__bench_publish__.html', route => route.fulfill({ status: 200, contentType: 'text/html', body: '<!doctype html><title>bench publisher</title><body style="margin:0;background:#000">' }))
    await benchPage.goto(`${job.origin}/__bench_publish__.html`)
    output.ua = await benchPage.evaluate(() => navigator.userAgent)
    mark('page')
    await benchPage.evaluate(`window.__bench = (${pagePublishers.toString()})()`)
    pages.push({ page: benchPage, labels: bench.map(p => p.label) })
  }
  const starting = bench.map(async spec => {
    try {
      mark('start')
      const { ok, attempt } = await benchPage.evaluate(s => window.__bench.start(s), spec)
      status.pubs[spec.label] = attempt
      mark('started')
      done(spec.label, ok, attempt.error)
    } catch (e) {
      done(spec.label, false, String(e))
    }
  })
  for (const spec of owned) {
    const page = await context.newPage()
    watch(page)
    pages.push({ page, labels: [spec.label] })
    starting.push((async () => {
      try {
        const driver = DRIVERS[spec.driver]
        if (!driver) throw new Error(`no driver for the ${spec.driver} page`)
        await driver(page, spec)
        await page.waitForFunction(() => globalThis.__benchHooks && globalThis.__benchHooks.pcs.some(p => p.connectedAt !== null), null, { timeout: 30000 })
        output.ua ||= await page.evaluate(() => navigator.userAgent)
        status.pubs[spec.label] = await page.evaluate(() => {
          const p = globalThis.__benchHooks.pcs.find(c => c.connectedAt !== null)
          return { postAt: p.offerAt, offerAt: p.offerAt, connectedAt: p.connectedAt, connectMs: p.connectedAt - p.offerAt }
        })
        done(spec.label, true)
      } catch (e) {
        done(spec.label, false, String(e))
      }
    })())
  }
  await Promise.all(starting)

  // The faults count from the time the runner wrote in `goPath`.
  const sleepUnlessStopped = async ms => {
    for (const end = Date.now() + ms; Date.now() < end && !existsSync(job.stopPath);) await sleep(Math.min(250, end - Date.now()))
  }
  const faulty = bench.filter(p => p.fault)
  const faults = (async () => {
    while (!existsSync(job.goPath) && !existsSync(job.stopPath)) await sleep(200)
    if (existsSync(job.stopPath)) return
    const t0 = Number(JSON.parse(readFileSync(job.goPath, 'utf8')).t0_wall_ms)
    await Promise.all(faulty.map(async spec => {
      const { at_s, down_s, delete: del } = spec.fault
      await sleepUnlessStopped(Math.max(0, t0 + at_s * 1000 - wallNow()))
      if (existsSync(job.stopPath)) return
      const down = await benchPage.evaluate(({ label, d }) => window.__bench.stop(label, d), { label: spec.label, d: del !== false })
      const downWall = down ? down.at : wallNow()
      await sleepUnlessStopped(down_s * 1000)
      if (existsSync(job.stopPath)) return
      const upWall = wallNow()
      let ok = false
      for (let i = 0; i < 10 && !ok && !existsSync(job.stopPath); i++) {
        ok = (await benchPage.evaluate(s => window.__bench.start(s), spec)).ok
        if (!ok) await sleep(1000)
      }
      output.events.push({ label: spec.label, down_wall_ms: downWall, up_wall_ms: upWall, down_s, deleted: del !== false, back: ok, ...(down || {}) })
    }))
  })()

  while (!existsSync(job.stopPath)) await sleep(250)
  mark('stop seen')
  await faults.catch(e => status.errors.push(`faults: ${String(e).slice(0, 160)}`))
  mark('faults done')
  for (const { page, labels } of pages) {
    const snapshot = await page.evaluate(() => (window.__bench ? window.__bench.dump() : globalThis.__benchSnapshot())).catch(e => ({ error: String(e) }))
    mark('dumped')
    const index = output.pages.push(snapshot) - 1
    for (const label of labels) output.publishers.push({ label, page: index })
    if (benchPage === page) for (const label of labels) await page.evaluate(({ l, d }) => window.__bench.stop(l, d), { l: label, d: true }).catch(() => null)
  }
  output.consoleErrors = consoleErrors
  output.channel = job.channel || 'msedge'
} catch (e) {
  output.error = String(e).slice(0, 500)
  status.errors.push(output.error)
  writeStatus()
}
output.status = status
// The output goes first (renamed into place, so the run never reads half of it): closing a browser that holds a
// camera file takes seconds on a quiet machine and half a minute on a loaded one, and the run does not wait for it.
writeFileSync(`${outPath}.tmp`, JSON.stringify(output))
renameSync(`${outPath}.tmp`, outPath)
mark('written')
await Promise.race([browser.close().catch(() => null), sleep(15000)])
mark('closed')
console.log(`publishers ${job.publishers.length} connected ${status.connected} failed ${status.failed} error ${output.error}`)
process.exit(0)

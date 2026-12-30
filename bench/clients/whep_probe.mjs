// WHEP browser probe: headless Edge (or Chromium) viewers of the server under test.
//
// Usage: node whep_probe.mjs <job.json> <out.json>
//
// job.json: { origin, channel, seconds, viewers: [{ label, url, headers, referenceWidth,
//             decode, classify, startDelayMs, cycles, holdAfterFirstFrameMs, gapMs, cycleDelaysMs, reconnect }],
//       maxFramesPerViewer, tileWidth?, noSandbox? }
//
// Per viewer: a recvonly RTCPeerConnection (video + audio), its offer POSTed to
// the WHEP URL once ICE gathering is done (non-trickle, as openIVR's frontend
// does), the answer applied, the track shown in a small <video>. For every
// presented frame (requestVideoFrameCallback) it records the wall time and,
// when `decode` is set, the 12-bit frame code read from the picture
// (clients/framecode.js). getStats() each second. First frame = from the POST
// to the first presented frame. With `cycles`, the viewer connects, waits for
// its first frame, holds `holdAfterFirstFrameMs`, closes, and starts again.
// With `reconnect`, a lost session is replaced as openIVR's live view does.
// With `classify` (with `decode`), each presented frame also says what it is: c(amera), s(late), d(ark slate) or o(ther)
// (framecode.js classifyRgba); a session lost on its own is a `resets` entry, an error of the <video> a `videoErrors` one.
//
// The page is served at <origin>/__bench_probe__.html by Playwright's router
// (never by the server under test), so the WHEP POST is same-origin. Playwright
// comes from the openIVR frontend's node_modules (OXRTC_PLAYWRIGHT_FROM).
import { createRequire } from 'node:module'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { playwrightFrom } from './playwright_from.mjs'
import { drain } from './drain.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const from = playwrightFrom(here)
const require = createRequire(from)
const { chromium, firefox } = require('playwright')

const [jobPath, outPath] = process.argv.slice(2)
const job = JSON.parse(readFileSync(jobPath, 'utf8'))
const frameCodeJs = readFileSync(join(here, 'framecode.js'), 'utf8')
const ticksJs = readFileSync(join(here, 'ticks.js'), 'utf8')

// A viewer is a 160x90 picture, or a tile of `tileWidth` px at 16:9 (the real
// case, RC5: openIVR's live grid lays its cameras out in tiles of 600 px and
// more, three to a row on a 1920 px screen).
const tileWidth = Math.max(16, Math.min(1920, Number(job.tileWidth) || 160))
const tileHeight = Math.round((tileWidth * 9) / 16)
const pageHtml = `<!doctype html><html><head><meta charset="utf-8"><title>bench probe</title>
<style>body{margin:0;background:#000}video{width:${tileWidth}px;height:${tileHeight}px;object-fit:contain}</style>
</head><body></body></html>`

// Runs in the page.
const pageMain = async job => {
  const fc = window.benchFrameCode
  const canvas = document.createElement('canvas')
  const ctx = canvas.getContext('2d', { willReadFrequently: true })
  const clockSkew = () => Date.now() - (performance.timeOrigin + performance.now())
  const result = { clockSkewStartMs: clockSkew(), viewers: [] }
  // Chromium enumerates every interface (loopback included) only for a page
  // granted media capture; otherwise it offers the default route's address
  // alone, which cannot reach a server bound to 127.0.0.1. A fake camera is
  // opened once and stopped: the grant is what counts.
  // (Firefox has no such rule: its preferences, set by the launcher, allow the loopback candidate, and its
  // getUserMedia would wait for a prompt nobody answers.)
  try {
    if (job.channel === 'firefox') throw new Error('not asked of Firefox')
    const media = await navigator.mediaDevices.getUserMedia({ video: true })
    media.getTracks().forEach(t => t.stop())
    result.mediaGrant = true
  } catch (e) {
    result.mediaGrant = String(e).slice(0, 120)
  }
  const wall = now => performance.timeOrigin + now
  const maxFrames = job.maxFramesPerViewer || 100000

  const gather = pc =>
    new Promise(resolve => {
      if (pc.iceGatheringState === 'complete') return resolve()
      const timer = setTimeout(resolve, 2000)
      pc.addEventListener('icegatheringstatechange', () => {
        if (pc.iceGatheringState === 'complete') {
          clearTimeout(timer)
          resolve()
        }
      })
    })

  // openIVR's RECONNECT_MIN_DELAY / RECONNECT_MAX_DELAY (stores/streaming.ts)
  const RECONNECT_MIN_MS = 1000
  const RECONNECT_MAX_MS = 30000
  // Resolves with the reason once the session is lost, by openIVR's rule:
  // failed or closed at once, disconnected after 5 s.
  const dropped = pc =>
    new Promise(resolve => {
      let timer
      const check = () => {
        const c = pc.connectionState
        const i = pc.iceConnectionState
        clearTimeout(timer)
        if (c === 'failed' || c === 'closed' || i === 'failed') return resolve(`${c}/${i}`)
        if (c === 'disconnected' || i === 'disconnected') {
          timer = setTimeout(() => {
            if (pc.connectionState === 'disconnected' || pc.iceConnectionState === 'disconnected')
              resolve('disconnected 5 s')
          }, 5000)
        }
      }
      pc.addEventListener('connectionstatechange', check)
      pc.addEventListener('iceconnectionstatechange', check)
      check()
    })

  const readCode = (video, referenceWidth) => {
    const vw = video.videoWidth
    if (!vw) return -1
    const band = fc.bandSize(vw, referenceWidth)
    if (canvas.width !== band.width || canvas.height !== band.height) {
      canvas.width = band.width
      canvas.height = band.height
    }
    ctx.drawImage(video, 0, 0, band.width, band.height, 0, 0, band.width, band.height)
    const px = ctx.getImageData(0, 0, band.width, band.height).data
    lastKind = fc.classifyRgba(px, band.width, vw, referenceWidth)
    return fc.decodeRgba(px, band.width, vw, referenceWidth)
  }
  // What the last picture read was (framecode.js classifyRgba): 'camera', 'slate' or 'other'.
  let lastKind = 'other'

  const statsOf = async pc => {
    const report = await pc.getStats()
    const codecs = {}
    const out = []
    report.forEach(s => {
      if (s.type === 'codec') codecs[s.id] = s.mimeType
    })
    report.forEach(s => {
      if (s.type !== 'inbound-rtp') return
      const keep = { wall: wall(performance.now()), kind: s.kind, codec: codecs[s.codecId] }
      for (const k of ['framesReceived', 'framesDecoded', 'framesDropped', 'framesPerSecond', 'freezeCount',
        'totalFreezesDuration', 'jitterBufferDelay', 'jitterBufferEmittedCount', 'totalDecodeTime',
        'frameWidth', 'frameHeight', 'decoderImplementation', 'packetsLost', 'packetsReceived', 'nackCount',
        'pliCount', 'keyFramesDecoded', 'bytesReceived', 'concealedSamples', 'totalSamplesReceived',
        'jitterBufferTargetDelay', 'jitterBufferMinimumDelay', 'estimatedPlayoutTimestamp',
        'removedSamplesForAcceleration', 'insertedSamplesForDeceleration', 'jitter',
        // W3: what decides smoothness under load - keyframe requests of each
        // kind, retransmissions, the spacing of decoded frames (its mean and
        // spread), the decode pipeline's delay, frames assembled from several
        // packets and packets the jitter buffer threw away.
        'firCount', 'totalInterFrameDelay', 'totalSquaredInterFrameDelay', 'retransmittedPacketsReceived',
        'retransmittedBytesReceived', 'totalProcessingDelay', 'framesAssembledFromMultiplePackets',
        'totalAssemblyTime', 'packetsDiscarded', 'pauseCount', 'totalPausesDuration']) {
        if (s[k] !== undefined) keep[k] = s[k]
      }
      out.push(keep)
    })
    return out
  }

  // The beep the synthetic camera sounds at the instant of its flash
  // (cams/media.py): each onset as the viewer hears it, on the page's clock,
  // so that lip sync is read from the picture and the sound themselves and
  // not from the dates a server puts on them (browser.py av_offsets). The
  // track also plays in the muted <video>: Chromium pulls a remote track's
  // sound only for a media element, and Web Audio gets that same playout.
  const listen = (track, record) => {
    if (record.beepContext) return
    try {
      const ctx = new AudioContext()
      record.beepContext = ctx
      record.beeps = []
      const source = ctx.createMediaStreamSource(new MediaStream([track]))
      const node = ctx.createScriptProcessor(256, 1, 1)
      let quiet = 0
      node.onaudioprocess = e => {
        const x = e.inputBuffer.getChannelData(0)
        // The input of a block is the one before its output's playbackTime.
        const start = e.playbackTime - x.length / ctx.sampleRate
        for (let i = 0; i < x.length; i++) {
          if (Math.abs(x[i]) < 0.1) {
            quiet++
            continue
          }
          if (quiet > ctx.sampleRate / 2 && record.beeps.length < 5000) {
            const out = ctx.getOutputTimestamp()
            const at = start + i / ctx.sampleRate
            record.beeps.push(Math.round(wall(out.performanceTime + (at - out.contextTime) * 1000) * 10) / 10)
          }
          quiet = 0
        }
      }
      source.connect(node)
      node.connect(ctx.destination)
    } catch (e) {
      record.beepError = String(e).slice(0, 200)
    }
  }

  const whepExchange = async (spec, sdp) => {
    const res = await fetch(spec.url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/sdp', ...(spec.headers || {}) },
      body: sdp,
    })
    return { res, answer: await res.text(), shimTimes: {} }
  }

  // The RTSPtoWeb client library's exchange (rtsp-to-webrtc 0.6.1 web_client.offer_stream_id): list the streams, add
  // the camera's address (or edit it when the stream is there with another one), post the offer as the form field
  // `data` (base64) and read the answer as base64 text. The older server's `POST /stream` (url, sdp64) is one request.
  // Times: `shimSetupMs` the listing and the add, `offerMs` the offer's POST to its answer.
  const shimExchange = async (shim, headers, sdp) => {
    const b64 = text => btoa(text)
    const fail = (status, text, times) => ({ res: { ok: false, status }, answer: text, shimTimes: times })
    const form = fields => new URLSearchParams(fields).toString()
    const formHeaders = { 'Content-Type': 'application/x-www-form-urlencoded', ...headers }
    const t0 = performance.now()
    if (shim.protocol === 'rtsptowebrtc') {
      const res = await fetch(shim.stream, { method: 'POST', headers: formHeaders, body: form({ url: shim.url, sdp64: b64(sdp) }) })
      const text = await res.text()
      const times = { shimSetupMs: 0, offerMs: performance.now() - t0 }
      if (!res.ok) return fail(res.status, text, times)
      let sdp64
      try {
        sdp64 = JSON.parse(text).sdp64
      } catch (e) {
        return fail(502, 'not JSON: ' + text.slice(0, 100), times)
      }
      return { res, answer: atob(sdp64 || ''), shimTimes: times }
    }
    const json = { 'Content-Type': 'application/json', ...headers }
    const list = await fetch(shim.streams, { headers })
    const listed = list.ok ? await list.json().catch(() => null) : null
    if (!list.ok) return fail(list.status, await list.text().catch(() => ''), { shimSetupMs: performance.now() - t0 })
    const known = listed && listed.payload && listed.payload[shim.id]
    const same = known && known.channels && known.channels['0'] && known.channels['0'].url === shim.url
    if (!same) {
      const step = await fetch(known ? shim.edit : shim.add, { method: 'POST', headers: json, body: JSON.stringify(shim.body) })
      if (!step.ok) return fail(step.status, await step.text().catch(() => ''), { shimSetupMs: performance.now() - t0 })
    }
    const t1 = performance.now()
    const res = await fetch(shim.webrtc, { method: 'POST', headers: formHeaders, body: form({ data: b64(sdp) }) })
    const text = await res.text()
    const times = { shimSetupMs: t1 - t0, offerMs: performance.now() - t1, shimReused: !!same }
    if (!res.ok) return fail(res.status, text, times)
    return { res, answer: atob(text.trim()), shimTimes: times }
  }

  const session = async (spec, record, reconnect = false) => {
    const pc = new RTCPeerConnection()
    pc.addTransceiver('video', { direction: 'recvonly' })
    pc.addTransceiver('audio', { direction: 'recvonly' })
    const video = document.createElement('video')
    video.muted = true
    video.autoplay = true
    video.playsInline = true
    document.body.appendChild(video)
    let firstFrame = null
    const frameSeen = new Promise(resolve => {
      const onFrame = (now, meta) => {
        if (firstFrame === null) {
          firstFrame = wall(now)
          resolve()
        }
        if (record.frames.length < maxFrames) {
          const idx = spec.decode ? readCode(video, spec.referenceWidth) : -1
          const frame = [Math.round(wall(now) * 10) / 10, idx, meta.presentedFrames]
          // `classify` (F24B1, scenarios with `always:`): a fourth entry says what the picture is - c(amera),
          // s(late) or o(ther) - so that a run can tell the camera's pictures from a slate's.
          if (spec.classify && spec.decode) frame.push(lastKind[0])
          record.frames.push(frame)
        }
        if (!record.closed) video.requestVideoFrameCallback(onFrame)
      }
      video.requestVideoFrameCallback(onFrame)
    })
    // A session that is lost without this probe closing it (F24B1: the viewers of an always-available run
    // never reconnect, so each loss is a `reset`; MediaMTX ends a session whose source drops, 'closed: terminated').
    let lost = false
    const lose = why => {
      if (lost || record.closed) return
      lost = true
      record.resets.push({ at: wall(performance.now()), why })
    }
    pc.addEventListener('connectionstatechange', () => {
      if (['failed', 'closed', 'disconnected'].includes(pc.connectionState)) lose(pc.connectionState)
    })
    // A decoder that gives up reaches the page as an error of the <video> element.
    video.addEventListener('error', () => {
      record.videoErrors.push({ at: wall(performance.now()), code: video.error ? video.error.code : null })
    })
    pc.ontrack = ev => {
      if (!video.srcObject) video.srcObject = ev.streams[0] || new MediaStream([ev.track])
      else video.srcObject.addTrack(ev.track)
      if (ev.track.kind === 'audio' && spec.decode) listen(ev.track, record)
    }
    await pc.setLocalDescription(await pc.createOffer())
    await gather(pc)
    const postAt = wall(performance.now())
    // HA02: through the RTSPtoWeb shim (shim_keys.py), the way Home Assistant's older integration asks; else WHEP.
    const { res, answer, shimTimes } = spec.shim
      ? await shimExchange(spec.shim, spec.headers || {}, pc.localDescription.sdp)
      : await whepExchange(spec, pc.localDescription.sdp)
    // the first frame, decomposed: answer, ICE connected, first track
    // Candidates are summarized, never recorded: they carry the machine's LAN
    // and public addresses.
    const candidateKinds = sdp =>
      sdp.split(/\r?\n/).filter(l => l.startsWith('a=candidate')).map(l => {
        const f = l.split(' ')
        const addr = f[4] || ''
        const where = addr === '127.0.0.1' || addr === '::1' ? 'loopback' : addr.endsWith('.local') ? 'mdns' : 'other'
        return `${(f[2] || '').toLowerCase()} ${f[7] || ''} ${where}`
      })
    const attempt = { postAt, reconnect, status: res.status, firstFrameMs: null, answerMs: wall(performance.now()) - postAt,
      offerCandidates: candidateKinds(pc.localDescription.sdp), answerCandidates: candidateKinds(answer), ...shimTimes }
    pc.addEventListener('iceconnectionstatechange', () => {
      if (pc.iceConnectionState === 'connected' && attempt.iceConnectedMs === undefined)
        attempt.iceConnectedMs = wall(performance.now()) - postAt
    })
    pc.addEventListener('track', () => {
      if (attempt.trackMs === undefined) attempt.trackMs = wall(performance.now()) - postAt
    })
    record.attempts.push(attempt)
    if (!res.ok) {
      attempt.error = answer.slice(0, 200)
      pc.close()
      video.remove()
      return { pc, video, ok: false }
    }
    await pc.setRemoteDescription({ type: 'answer', sdp: answer })
    const timeout = new Promise(resolve => setTimeout(resolve, 30000))
    await Promise.race([frameSeen, timeout])
    if (firstFrame !== null) attempt.firstFrameMs = firstFrame - postAt
    else attempt.error = 'no frame within 30 s'
    return { pc, video, ok: firstFrame !== null }
  }

  const runViewer = async spec => {
    const record = { label: spec.label, attempts: [], frames: [], stats: [], closed: false, resets: [], videoErrors: [],
      // the readings of getStats(), bounded for a run of hours (clients/ticks.js)
      ticks: globalThis.benchTicks.createTickKeeper(job.maxStatsTicks || 3600) }
    result.viewers.push(record)
    const cycles = spec.cycles || 0
    try {
      // arrives late (AA02: `stagger_ms`): the viewers of a group come one after the other
      if (spec.startDelayMs) await new Promise(r => setTimeout(r, spec.startDelayMs))
      if (cycles > 0) {
        for (let i = 0; i < cycles; i++) {
          // spread over the camera's GOP (browser.py cycle_delays): without it
          // every offer landed at the same phase of the GOP
          const delay = (spec.cycleDelaysMs || [])[i] || 0
          if (delay) await new Promise(r => setTimeout(r, delay))
          const s = await session(spec, record)
          await new Promise(r => setTimeout(r, spec.holdAfterFirstFrameMs || 1000))
          record.closed = true
          s.pc.close()
          s.video.remove()
          record.closed = false
          // cold start (L03): give the server time to drop its idle source
          if (spec.gapMs) await new Promise(r => setTimeout(r, spec.gapMs))
        }
        return
      }
      let s = await session(spec, record)
      if (!s.ok && !spec.reconnect) return
      const timer = setInterval(async () => {
        try {
          if (s.ok) record.ticks.add(await statsOf(s.pc))
        } catch (e) {
          record.statsError = String(e)
        }
      }, 1000)
      record.stop = () => {
        clearInterval(timer)
        record.closed = true
        s.pc.close()
      }
      if (!spec.reconnect) return
      // openIVR's live view (frontend/src/stores/streaming.ts): a session that
      // fails, closes, or stays disconnected 5 s is replaced after 1 s, 2 s,
      // 4 s ... up to 30 s; the delay resets once a session shows a picture.
      record.reconnects = []
      let attempts = 0
      for (;;) {
        if (s.ok) {
          attempts = 0
          record.reconnects.push({ droppedAt: null, why: await dropped(s.pc) })
          record.reconnects[record.reconnects.length - 1].droppedAt = wall(performance.now())
        }
        if (record.closed) return
        s.pc.close()
        s.video.remove()
        const delay = Math.min(RECONNECT_MIN_MS * 2 ** attempts, RECONNECT_MAX_MS)
        attempts++
        await new Promise(r => setTimeout(r, delay))
        if (record.closed) return
        try {
          s = await session(spec, record, true)
        } catch (e) {
          record.reconnectError = String(e).slice(0, 200)
          s = { pc: { close() {} }, video: { remove() {} }, ok: false }
        }
      }
    } catch (e) {
      record.error = String(e).slice(0, 300)
    }
  }

  window.__benchStop = () => {
    for (const v of result.viewers) if (v.stop) v.stop()
    result.clockSkewEndMs = clockSkew()
    for (const v of result.viewers) {
      if (v.ticks.seen > 0) {
        v.stats = v.ticks.flat()
        v.statsStride = v.ticks.stride // 1 = every second kept; 2 = every other second ...
      }
      delete v.ticks
      delete v.stop
      if (v.beepContext) v.beepContext.close()
      delete v.beepContext
    }
    return result
  }
  await Promise.all(job.viewers.map(runViewer))
  return true
}

const isFirefox = job.channel === 'firefox'
const channel = isFirefox || job.channel === 'chromium' ? undefined : job.channel || 'msedge'
// The servers' APIs listen on 127.0.0.1 only and every answer offers a
// 127.0.0.1 candidate. Chromium does not gather loopback candidates by
// default and hides its host addresses behind mDNS names: these two
// switches let it offer real host candidates, loopback included. Firefox has
// the same two as preferences (media.peerconnection.ice.loopback, and its
// address obfuscation off) and plays media with no gesture by its own pref.
// R03's lab (netem_lab.py) points the page at the lab's address (10.77.0.1), not at loopback. The page is
// fulfilled by Playwright's router, so Chromium counts it as a public, insecure context and its local-network
// checks refuse the same-origin fetch to a private address ("Failed to fetch", a CORS error naming the more
// private address space): the checks are switched off for a probe whose origin is not loopback. On loopback
// (every other scenario) the arguments are unchanged.
const hostName = new URL(job.origin).hostname
const loopbackOrigin = hostName === 'localhost' || hostName === '127.0.0.1' || hostName === '[::1]'
const disabledFeatures = ['WebRtcHideLocalIpsWithMdns',
  ...(loopbackOrigin ? [] : ['LocalNetworkAccessChecks', 'BlockInsecurePrivateNetworkRequests', 'PrivateNetworkAccessSendPreflights'])]
const browser = isFirefox
  ? await firefox.launch({
    headless: true,
    firefoxUserPrefs: {
      'media.peerconnection.ice.loopback': true,
      'media.peerconnection.ice.obfuscate_host_addresses': false,
      'media.autoplay.default': 0,
      'media.autoplay.blocking_policy': 0,
    },
  })
  : await chromium.launch({
    channel,
    headless: true,
    args: [
      '--autoplay-policy=no-user-gesture-required',
      '--allow-loopback-in-peer-connection',
      `--disable-features=${disabledFeatures.join(',')}`,
      '--use-fake-ui-for-media-stream',
      '--use-fake-device-for-media-stream',
      // a probe run as root, in the netem lab's namespace (R03), as Chromium refuses without it
      ...(job.noSandbox ? ['--no-sandbox'] : []),
    ],
  })
let output = { error: null }
try {
  const viewport = job.tileWidth ? { width: 1920, height: 1080 } : { width: 1280, height: 720 }
  const context = await browser.newContext(isFirefox ? { viewport } : { viewport, permissions: ['camera'] })
  const page = await context.newPage()
  const consoleErrors = []
  page.on('console', m => {
    if (m.type() === 'error' && consoleErrors.length < 50) consoleErrors.push(m.text().slice(0, 200))
  })
  await page.route('**/__bench_probe__.html', route =>
    route.fulfill({ status: 200, contentType: 'text/html', body: pageHtml })
  )
  await page.goto(`${job.origin}/__bench_probe__.html`)
  await page.addScriptTag({ content: frameCodeJs })
  await page.addScriptTag({ content: ticksJs })
  const launchedAt = Date.now()
  // Connections run in the page; the run lasts `seconds` from launch, whatever
  // the connections took (a stuck viewer is a result, not a hang).
  let pageError = null
  const connecting = page.evaluate(pageMain, job).then(v => { if (typeof v === 'string') pageError = v; return v }).catch(e => { pageError = String(e).slice(0, 400); return pageError })
  await Promise.race([connecting, page.waitForTimeout(job.seconds * 1000)])
  const left = job.seconds * 1000 - (Date.now() - launchedAt)
  if (left > 0) await page.waitForTimeout(left)
  // in pieces: one evaluate cannot return a day of readings (drain.mjs)
  const data = await drain(page)
  output = { ...output, ...data, pageError, launchedAt, seconds: job.seconds, channel: isFirefox ? 'firefox' : channel || 'chromium',
    ua: await page.evaluate(() => navigator.userAgent), consoleErrors }
} catch (e) {
  output.error = String(e).slice(0, 500)
} finally {
  // written before the browser closes: a close can take 15-30 s on a loaded machine, and a run that gives up on a
  // slow process must still find what was measured
  writeFileSync(outPath, JSON.stringify(output))
  const frames = (output.viewers || []).reduce((n, v) => n + v.frames.length, 0)
  console.log(`viewers ${(output.viewers || []).length} frames ${frames} error ${output.error}`)
  await browser.close()
}

// WEB1: what a WebRTC server answers a headless Edge for VP8, VP9 and AV1, and what Edge shows.
//
// Usage: node edge_whep.mjs <job.json> <out.json>
//
// job.json: { origin, whepUrl, codec, seconds, loopFrames, referenceWidth?, joinDelayMs?, headers? }
//   codec: 'any' (Edge's whole default offer) | 'vp8' | 'vp9p0' | 'vp9p2' | 'av1' | 'h264' (the offer's codecs are
//   restricted with setCodecPreferences to that one, plus its RTX line).
//
// One recvonly video transceiver; the offer is POSTed to the WHEP URL once ICE gathering is done (non-trickle). The
// output keeps the complete offer and answer text (candidates blanked), the codec list Edge's
// RTCRtpReceiver.getCapabilities reports, the time from the POST to the answer, to the connected ICE state, to the
// track and to the first presented frame, the frame code (bench/framecode.py) read from every presented picture and
// the gaps in it (a code step other than +1 modulo `loopFrames` is a missing or repeated picture), and getStats()
// every second (codec, frames decoded, key frames, freezes, PLI/FIR/NACK counts, size, decoder).
//
// The page is served at <origin>/__web_video__.html by Playwright's router, so the POST is same-origin and
// Playwright comes from the openIVR frontend's node_modules (clients/playwright_from.mjs).
import { createRequire } from 'node:module'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { playwrightFrom } from '../clients/playwright_from.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const require = createRequire(playwrightFrom(here))
const { chromium } = require('playwright')

const [jobPath, outPath] = process.argv.slice(2)
const job = JSON.parse(readFileSync(jobPath, 'utf8'))
const frameCodeJs = readFileSync(join(here, '..', 'clients', 'framecode.js'), 'utf8')

const pageHtml = `<!doctype html><html><head><meta charset="utf-8"><title>web video</title>
<style>body{margin:0;background:#000}video{width:640px;height:360px}</style></head><body></body></html>`

const pageMain = async job => {
  const fc = window.benchFrameCode
  const wall = now => performance.timeOrigin + now
  const out = { codec: job.codec, whepUrl: job.whepUrl, codes: [], stats: [] }
  try {
    const media = await navigator.mediaDevices.getUserMedia({ video: true })
    media.getTracks().forEach(t => t.stop())
  } catch (e) {
    out.mediaGrantError = String(e).slice(0, 120)
  }
  const caps = RTCRtpReceiver.getCapabilities('video')
  out.capabilities = caps.codecs.map(c => `${c.mimeType} ${c.clockRate} ${c.sdpFmtpLine || ''}`.trim())
  // The candidates carry this machine's addresses: kept as kinds only.
  const blank = sdp => sdp.split(/\r?\n/).map(l => (l.startsWith('a=candidate') ? 'a=candidate:<blanked>' : l)).join('\r\n')

  const pc = new RTCPeerConnection()
  const tx = pc.addTransceiver('video', { direction: 'recvonly' })
  if (job.codec !== 'any') {
    const want = {
      vp8: c => c.mimeType === 'video/VP8',
      vp9p0: c => c.mimeType === 'video/VP9' && /profile-id=0/.test(c.sdpFmtpLine || ''),
      vp9p2: c => c.mimeType === 'video/VP9' && /profile-id=2/.test(c.sdpFmtpLine || ''),
      av1: c => c.mimeType === 'video/AV1',
      h264: c => c.mimeType === 'video/H264',
    }[job.codec]
    const kept = caps.codecs.filter(want)
    if (!kept.length) {
      out.error = `Edge offers no ${job.codec}`
      return out
    }
    tx.setCodecPreferences([...kept, ...caps.codecs.filter(c => c.mimeType === 'video/rtx')])
  }
  const video = document.createElement('video')
  video.muted = true
  video.autoplay = true
  video.playsInline = true
  document.body.appendChild(video)
  let first = null
  let postAt = 0
  let prev = -1
  const loop = job.loopFrames
  out.gaps = []
  const onFrame = (now, meta) => {
    if (first === null) first = wall(now)
    const vw = video.videoWidth
    let code = -1
    if (vw) {
      const band = fc.bandSize(vw, vw)
      const canvas = onFrame.canvas || (onFrame.canvas = document.createElement('canvas'))
      canvas.width = band.width
      canvas.height = band.height
      const ctx = canvas.getContext('2d', { willReadFrequently: true })
      ctx.drawImage(video, 0, 0, band.width, band.height, 0, 0, band.width, band.height)
      code = fc.decodeRgba(ctx.getImageData(0, 0, band.width, band.height).data, band.width, vw, vw)
    }
    if (out.codes.length < 5000) out.codes.push([Math.round((wall(now) - postAt) * 10) / 10, code, vw, meta.presentedFrames])
    if (code >= 0 && prev >= 0) {
      const step = (code - prev + loop) % loop
      if (step !== 1) out.gaps.push({ at: out.codes.length - 1, from: prev, to: code, step })
    }
    if (code >= 0) prev = code
    video.requestVideoFrameCallback(onFrame)
  }
  video.requestVideoFrameCallback(onFrame)
  const trackAt = new Promise(resolve => {
    pc.ontrack = ev => {
      out.trackMs = wall(performance.now()) - postAt
      video.srcObject = ev.streams[0] || new MediaStream([ev.track])
      resolve()
    }
  })
  pc.addEventListener('iceconnectionstatechange', () => {
    if (pc.iceConnectionState === 'connected' && out.iceConnectedMs === undefined) out.iceConnectedMs = wall(performance.now()) - postAt
  })
  await pc.setLocalDescription(await pc.createOffer())
  if (pc.iceGatheringState !== 'complete') {
    await new Promise(resolve => {
      const timer = setTimeout(resolve, 2000)
      pc.addEventListener('icegatheringstatechange', () => {
        if (pc.iceGatheringState === 'complete') { clearTimeout(timer); resolve() }
      })
    })
  }
  out.offer = blank(pc.localDescription.sdp)
  if (job.joinDelayMs) await new Promise(r => setTimeout(r, job.joinDelayMs))
  postAt = wall(performance.now())
  const res = await fetch(job.whepUrl, {
    method: 'POST',
    headers: { 'Content-Type': 'application/sdp', ...(job.headers || {}) },
    body: pc.localDescription.sdp,
  })
  const answer = await res.text()
  out.answerStatus = res.status
  out.answerMs = wall(performance.now()) - postAt
  out.answer = res.ok ? blank(answer) : answer.slice(0, 600)
  if (!res.ok) {
    pc.close()
    return out
  }
  await pc.setRemoteDescription({ type: 'answer', sdp: answer })
  const started = performance.now()
  const sample = async () => {
    const report = await pc.getStats()
    const codecs = {}
    report.forEach(s => { if (s.type === 'codec') codecs[s.id] = `${s.mimeType} ${s.sdpFmtpLine || ''}`.trim() })
    report.forEach(s => {
      if (s.type !== 'inbound-rtp' || s.kind !== 'video') return
      const keep = { t: Math.round(performance.now() - started), codec: codecs[s.codecId] }
      for (const k of ['framesReceived', 'framesDecoded', 'framesDropped', 'keyFramesDecoded', 'freezeCount', 'pliCount',
        'firCount', 'nackCount', 'packetsReceived', 'packetsLost', 'bytesReceived', 'frameWidth', 'frameHeight',
        'decoderImplementation', 'framesPerSecond', 'totalDecodeTime', 'jitterBufferDelay',
        'jitterBufferEmittedCount']) if (s[k] !== undefined) keep[k] = s[k]
      out.stats.push(keep)
    })
  }
  const timer = setInterval(() => sample().catch(() => {}), 1000)
  await new Promise(r => setTimeout(r, job.seconds * 1000))
  clearInterval(timer)
  await sample().catch(() => {})
  if (first !== null) out.firstFrameMs = first - postAt
  out.iceState = pc.iceConnectionState
  out.connectionState = pc.connectionState
  out.videoSize = [video.videoWidth, video.videoHeight]
  out.frames = out.codes.length
  pc.close()
  return out
}

const browser = await chromium.launch({
  channel: job.channel || 'msedge',
  headless: true,
  args: ['--autoplay-policy=no-user-gesture-required', '--allow-loopback-in-peer-connection',
    '--disable-features=WebRtcHideLocalIpsWithMdns', '--use-fake-ui-for-media-stream',
    '--use-fake-device-for-media-stream'],
})
let output = { error: null }
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 720 }, permissions: ['camera'] })
  const page = await context.newPage()
  await page.route('**/__web_video__.html', route => route.fulfill({ status: 200, contentType: 'text/html', body: pageHtml }))
  await page.goto(`${job.origin}/__web_video__.html`)
  await page.addScriptTag({ content: frameCodeJs })
  const data = await page.evaluate(pageMain, job)
  output = { ...output, ...data, ua: await page.evaluate(() => navigator.userAgent), browserVersion: browser.version() }
} catch (e) {
  output.error = String(e).slice(0, 500)
} finally {
  writeFileSync(outPath, JSON.stringify(output, null, 1))
  console.log(`codec ${job.codec} status ${output.answerStatus} first ${output.firstFrameMs} frames ${output.frames} error ${output.error}`)
  await browser.close()
}

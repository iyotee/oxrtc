// What a browser hears of an audio-only stream (AUD1): headless Edge, one recvonly audio RTCPeerConnection per
// viewer, the offer POSTed to the server's WebRTC endpoint (WHEP, or go2rtc's `/api/webrtc?src=`), the sound
// listened to for `seconds` and measured three ways: the codec the browser negotiated (getStats), the energy and the
// samples the decoder produced (getStats), and the beep onsets a Web Audio node sees (the rule of
// clients/whep_probe.mjs: a sample over 0.1 after half a second under it).
//
// Usage: node listen_probe.mjs <job.json> <out.json>
// job.json: { origin, seconds, viewers: [{ label, url, offerCodecs?: [{pt, name, clock, channels}] }] }
//   `origin` is where the page is served from (the signalling server's own origin, so the POST is same-origin);
//   `offerCodecs` adds rtpmap lines to the browser's own offer (a codec Edge does not offer by itself, to learn
//   whether it can decode it when the server answers it).
import { createRequire } from 'node:module'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { playwrightFrom } from '../clients/playwright_from.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const require = createRequire(playwrightFrom(join(here, '..', 'clients')))
const { chromium } = require('playwright')
const [jobPath, outPath] = process.argv.slice(2)
const job = JSON.parse(readFileSync(jobPath, 'utf8'))

// Runs in the page.
const pageMain = async job => {
  const result = { viewers: [] }
  try {
    const media = await navigator.mediaDevices.getUserMedia({ video: true })
    media.getTracks().forEach(t => t.stop())
  } catch (e) {
    result.mediaGrant = String(e).slice(0, 120)
  }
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
  const addCodecs = (sdp, codecs) => {
    const lines = sdp.split('\r\n')
    const at = lines.findIndex(l => l.startsWith('m=audio'))
    if (at < 0 || !codecs.length) return sdp
    lines[at] += codecs.map(c => ' ' + c.pt).join('')
    const end = lines.findIndex((l, i) => i > at && l.startsWith('m='))
    const extra = codecs.map(c => `a=rtpmap:${c.pt} ${c.name}/${c.clock}${c.channels > 1 ? '/' + c.channels : ''}`)
    lines.splice(end < 0 ? lines.length - 1 : end, 0, ...extra)
    return lines.join('\r\n')
  }
  const run = async spec => {
    const rec = { label: spec.label, beeps: [], error: null }
    result.viewers.push(rec)
    try {
      const pc = new RTCPeerConnection()
      rec.pc = pc
      pc.addTransceiver('audio', { direction: 'recvonly' })
      const stream = new MediaStream()
      pc.ontrack = e => {
        rec.trackAt = performance.now()
        stream.addTrack(e.track)
        const audio = document.createElement('audio')
        audio.autoplay = true
        audio.srcObject = stream
        document.body.appendChild(audio)
        try {
          const ctx = new AudioContext()
          rec.ctx = ctx
          const node = ctx.createScriptProcessor(256, 1, 1)
          let quiet = ctx.sampleRate
          node.onaudioprocess = ev => {
            const x = ev.inputBuffer.getChannelData(0)
            for (let i = 0; i < x.length; i++) {
              if (Math.abs(x[i]) < 0.1) { quiet++; continue }
              if (quiet > ctx.sampleRate / 2 && rec.beeps.length < 500) rec.beeps.push(Math.round(performance.now()))
              quiet = 0
            }
          }
          ctx.createMediaStreamSource(new MediaStream([e.track])).connect(node)
          node.connect(ctx.destination)
        } catch (err) {
          rec.beepError = String(err).slice(0, 200)
        }
      }
      const offer = await pc.createOffer()
      const sdp = addCodecs(offer.sdp, spec.offerCodecs || [])
      rec.offerCodecs = [...sdp.matchAll(/a=rtpmap:(\d+) ([^\r\n]+)/g)].map(m => `${m[1]} ${m[2]}`)
      await pc.setLocalDescription({ type: 'offer', sdp })
      await gather(pc)
      const posted = pc.localDescription.sdp
      const resp = await fetch(spec.url, { method: 'POST', headers: { 'Content-Type': 'application/sdp' }, body: posted })
      rec.httpStatus = resp.status
      const answer = await resp.text()
      if (resp.status >= 300) {
        rec.error = 'answer refused: ' + answer.slice(0, 300)
        return
      }
      rec.answer = answer.slice(0, 3000)
      rec.answerCodecs = [...answer.matchAll(/a=rtpmap:(\d+) ([^\r\n]+)/g)].map(m => `${m[1]} ${m[2]}`)
      await pc.setRemoteDescription({ type: 'answer', sdp: answer })
    } catch (err) {
      rec.error = String(err).slice(0, 300)
    }
  }
  await Promise.all(job.viewers.map(run))
  await new Promise(r => setTimeout(r, job.seconds * 1000))
  for (const rec of result.viewers) {
    if (!rec.pc) continue
    const stats = await rec.pc.getStats()
    const reports = [...stats.values()]
    const inbound = reports.find(s => s.type === 'inbound-rtp' && s.kind === 'audio')
    if (inbound) {
      const codec = reports.find(s => s.id === inbound.codecId)
      rec.negotiated = codec ? `${codec.mimeType} pt${codec.payloadType} ${codec.clockRate}/${codec.channels || 1}` : null
      for (const k of ['packetsReceived', 'bytesReceived', 'packetsLost', 'totalSamplesReceived', 'concealedSamples',
        'totalAudioEnergy', 'totalSamplesDuration', 'audioLevel', 'jitter']) rec[k] = inbound[k]
    }
    rec.iceState = rec.pc.iceConnectionState
    rec.connectionState = rec.pc.connectionState
    rec.pc.close()
    if (rec.ctx) rec.ctx.close()
    delete rec.pc
    delete rec.ctx
  }
  return result
}

const browser = await chromium.launch({
  channel: job.channel || 'msedge',
  headless: true,
  args: ['--autoplay-policy=no-user-gesture-required', '--allow-loopback-in-peer-connection',
    '--disable-features=WebRtcHideLocalIpsWithMdns', '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream'],
})
let output = { error: null }
try {
  const context = await browser.newContext({ permissions: ['camera'] })
  const page = await context.newPage()
  await page.route('**/__aud1_probe__.html', route =>
    route.fulfill({ status: 200, contentType: 'text/html', body: '<!doctype html><title>aud1</title>' }))
  await page.goto(`${job.origin}/__aud1_probe__.html`)
  const data = await page.evaluate(pageMain, job)
  output = { ...output, ...data, ua: await page.evaluate(() => navigator.userAgent) }
} catch (e) {
  output.error = String(e).slice(0, 500)
} finally {
  writeFileSync(outPath, JSON.stringify(output))
  await browser.close()
}

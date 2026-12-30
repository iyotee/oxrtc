// A browser's microphone to a camera's speaker (TW02): headless Edge with a fake capture device that plays a WAV file
// of tone bursts, one WebRTC session to the server over go2rtc's WebSocket dialect (/api/ws?src=<stream>: the page of
// both servers, `webrtc/offer` with an audio line that only sends), and what the page saw of it.
//
// Usage: node mic_bench.mjs <job.json> <out.json>
//
// job.json: { upstream, auth, wsPath, wav, seconds, channel, noSandbox? }
// out.json: { error, gumWallMs, onsets[] (the page's own hearing of each burst, wall ms), offerWallMs, connectedWallMs, answer,
//             errors[], messages[], stats[] }
//
// The fake device reads the file from its start when the page opens the microphone (`getUserMedia`), so the k-th burst of the
// file is spoken `gumWallMs + onset_k`: the figure is relative (the same browser against each contender), not the browser's
// own capture latency. The page is served by the bench's page server (clients/page_server.mjs, the server's credential added
// there), so the WebSocket is same-origin. Playwright comes from the openIVR frontend's node_modules (playwright_from.mjs).
import { createRequire } from 'node:module'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { playwrightFrom } from './playwright_from.mjs'
import { serve } from './page_server.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const require = createRequire(playwrightFrom(here))
const { chromium } = require('playwright')

const [jobPath, outPath] = process.argv.slice(2)
const job = JSON.parse(readFileSync(jobPath, 'utf8'))

const PAGE = `<!doctype html><html><head><meta charset="utf-8"><title>mic bench</title></head><body>
<video id=v autoplay muted playsinline width=160></video><script>
const S = window.S = { errors: [], messages: [], stats: [], answer: false, outcome: null }
const note = e => S.errors.push(String((e && e.message) || e).slice(0, 240))
window.start = async (wsPath) => {
  try {
    const media = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false } })
    S.gumWallMs = Date.now()
    // What the page itself hears of its microphone: the wall time of each burst's onset (the analyser's rising edge), so that
    // the latency to the camera is absolute, from the sound existing in the page to its packet at the camera.
    S.onsets = []
    try {
      const ctx = new AudioContext(); await ctx.resume()
      const an = ctx.createAnalyser(); an.fftSize = 256; ctx.createMediaStreamSource(media).connect(an)
      const buf = new Float32Array(an.fftSize); let loud = false
      setInterval(() => {
        an.getFloatTimeDomainData(buf)
        let sum = 0; for (const v of buf) sum += v * v
        const rms = Math.sqrt(sum / buf.length)
        if (!loud && rms > 0.05) { loud = true; S.onsets.push(Date.now()) } else if (loud && rms < 0.01) loud = false
      }, 3)
    } catch (x) { note('analyser: ' + x) }
    const pc = new RTCPeerConnection({ iceServers: [] }); window.pc = pc
    pc.addTransceiver('video', { direction: 'recvonly' })
    pc.addTransceiver(media.getAudioTracks()[0], { direction: 'sendonly' })
    pc.onconnectionstatechange = () => { if (pc.connectionState === 'connected') S.connectedWallMs = Date.now() }
    const ws = new WebSocket('ws://' + location.host + wsPath); window.ws = ws
    const queued = []
    pc.onicecandidate = e => { if (e.candidate) { const m = JSON.stringify({ type: 'webrtc/candidate', value: e.candidate.candidate }); ws.readyState === 1 ? ws.send(m) : queued.push(m) } }
    ws.onerror = () => note('websocket error')
    ws.onclose = e => { S.wsClosed = e.code }
    ws.onopen = async () => {
      await pc.setLocalDescription(await pc.createOffer())
      S.offerWallMs = Date.now()
      ws.send(JSON.stringify({ type: 'webrtc/offer', value: pc.localDescription.sdp }))
      queued.splice(0).forEach(m => ws.send(m))
    }
    ws.onmessage = async e => {
      let m; try { m = JSON.parse(e.data) } catch { return }
      if (S.messages.length < 60) S.messages.push({ type: m.type, value: typeof m.value === 'string' ? m.value.slice(0, 160) : m.value })
      if (m.type === 'webrtc/answer') { S.answer = true; try { await pc.setRemoteDescription({ type: 'answer', sdp: m.value }) } catch (x) { note(x) } }
      else if (m.type === 'webrtc/candidate' && m.value) pc.addIceCandidate({ candidate: m.value, sdpMid: '0' }).catch(() => {})
      else if (m.type === 'error') note('server: ' + m.value)
    }
    setInterval(async () => {
      try {
        const out = { now: Date.now(), state: pc.connectionState }
        for (const r of (await pc.getStats()).values()) if (r.type === 'outbound-rtp' && r.kind === 'audio') {
          out.packetsSent = r.packetsSent; out.bytesSent = r.bytesSent; out.codec = r.codecId
        }
        S.stats.push(out)
      } catch (x) { note(x) }
    }, 1000)
  } catch (x) { note(x) }
}
</script></body></html>`

const server = await serve({ upstream: job.upstream, auth: job.auth }, { pages: { '/__mic__.html': PAGE } })
const origin = 'http://127.0.0.1:' + server.address().port
const out = { error: null }
const browser = await chromium.launch({
  channel: job.channel || 'msedge',
  headless: true,
  args: ['--allow-loopback-in-peer-connection', '--disable-features=WebRtcHideLocalIpsWithMdns', '--use-fake-ui-for-media-stream',
    '--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required', `--use-file-for-fake-audio-capture=${job.wav}%noloop`, ...(job.noSandbox ? ['--no-sandbox'] : [])],
})
try {
  const context = await browser.newContext({ permissions: ['microphone'] })
  const page = await context.newPage()
  await page.goto(origin + '/__mic__.html')
  await page.evaluate(path => window.start(path), job.wsPath)
  await new Promise(r => setTimeout(r, Math.round(job.seconds * 1000)))
  Object.assign(out, await page.evaluate(() => ({ ...window.S, state: window.pc && window.pc.connectionState })))
  await page.evaluate(() => { try { window.ws.close(); window.pc.close() } catch (e) { /* closing */ } })
} catch (error) {
  out.error = String(error && error.message || error).slice(0, 400)
} finally {
  writeFileSync(outPath, JSON.stringify(out))
  await browser.close().catch(() => {})
  server.close()
}

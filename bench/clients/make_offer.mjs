// A real browser's WebRTC offer (headless Edge): video and audio, receive only, ICE gathered (loopback included).
//
// Usage: node make_offer.mjs <out.sdp>
//
// HA02L drives the rtsp-to-webrtc library with it: a client library that is not a browser still posts an offer a
// browser made, as Home Assistant's frontend does. Playwright comes from the openIVR frontend's node_modules
// (OXRTC_PLAYWRIGHT_FROM, clients/playwright_from.mjs).
import { createRequire } from 'node:module'
import { writeFileSync } from 'node:fs'
import { dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { playwrightFrom } from './playwright_from.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const require = createRequire(playwrightFrom(here))
const { chromium } = require('playwright')

const [outPath] = process.argv.slice(2)
const channel = process.env.OXRTC_BROWSER_CHANNEL || 'msedge'
const browser = await chromium.launch({
  channel: channel === 'chromium' ? undefined : channel,
  headless: true,
  args: ['--allow-loopback-in-peer-connection', '--disable-features=WebRtcHideLocalIpsWithMdns',
    '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream'],
})
try {
  const page = await browser.newPage()
  // a secure context (loopback) is what getUserMedia needs: a page of our own, served by the router
  await page.route('http://127.0.0.1/offer.html', route =>
    route.fulfill({ contentType: 'text/html', body: '<!doctype html><title>offer</title>' }))
  await page.goto('http://127.0.0.1/offer.html')
  const sdp = await page.evaluate(async () => {
    const media = await navigator.mediaDevices.getUserMedia({ video: true }).catch(() => null)
    if (media) media.getTracks().forEach(t => t.stop())
    const pc = new RTCPeerConnection()
    pc.addTransceiver('video', { direction: 'recvonly' })
    pc.addTransceiver('audio', { direction: 'recvonly' })
    await pc.setLocalDescription(await pc.createOffer())
    await new Promise(resolve => {
      if (pc.iceGatheringState === 'complete') return resolve()
      const timer = setTimeout(resolve, 2000)
      pc.addEventListener('icegatheringstatechange', () => {
        if (pc.iceGatheringState === 'complete') {
          clearTimeout(timer)
          resolve()
        }
      })
    })
    const text = pc.localDescription.sdp
    pc.close()
    return text
  })
  writeFileSync(outPath, sdp, 'utf8')
  console.log(`offer ${sdp.length} bytes`)
} finally {
  await browser.close()
}

// `GET /api/stream.ts` in a real browser (headless Edge through Playwright):
// mpegts.js (Apache-2.0, the library of flv.js's family) reads the endless
// MPEG-TS body with fetch and feeds a <video> through Media Source Extensions;
// the picture must start, its currentTime follow the wall clock, its decoded
// frames grow and its pixels be a picture (not black). Run by hand or by the
// ignored `edge_plays_stream_ts` test of apps/oxrtc/tests/stream_ts.rs:
//
//   node crates/api/tests/browser/stream_ts.mjs <url of stream.ts> [seconds]
//
// mpegts.js is never part of the repository: install it in a scratch directory
// (`npm install mpegts.js`) and name that directory in OXRTC_MPEGTS_FROM (the
// folder that holds node_modules). The page is the server's own root, so the
// fetch is same-origin whatever the CORS rules are. Playwright comes from the
// openIVR frontend's node_modules (OXRTC_PLAYWRIGHT_FROM names another
// package.json); OXRTC_BROWSER_CHANNEL picks the browser (msedge by default).
//
// Prints one JSON line and exits 0 when the picture played, 1 when it did not.
import { createRequire } from 'node:module'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { readFileSync } from 'node:fs'

const here = dirname(fileURLToPath(import.meta.url))
const from =
  process.env.OXRTC_PLAYWRIGHT_FROM || join(here, '..', '..', '..', '..', '..', 'openIVR', 'frontend', 'package.json')
const require = createRequire(from)
const { chromium } = require('playwright')

const url = process.argv[2]
const seconds = Number(process.argv[3] || 6)
const library = process.env.OXRTC_MPEGTS_FROM
if (!url || !library) {
  console.error('usage: OXRTC_MPEGTS_FROM=<dir with node_modules/mpegts.js> node stream_ts.mjs <url of stream.ts> [seconds]')
  process.exit(2)
}
const script = readFileSync(join(library, 'node_modules', 'mpegts.js', 'dist', 'mpegts.js'), 'utf8')
const origin = new URL(url).origin
const channel = process.env.OXRTC_BROWSER_CHANNEL === 'chromium' ? undefined : process.env.OXRTC_BROWSER_CHANNEL || 'msedge'
const browser = await chromium.launch({ channel, headless: true, args: ['--autoplay-policy=no-user-gesture-required'] })
let result
try {
  const page = await browser.newPage()
  await page.goto(`${origin}/`, { waitUntil: 'domcontentloaded' }).catch(() => {})
  await page.evaluate(script)
  result = await page.evaluate(
    async ({ url, seconds }) => {
      if (!window.mpegts?.isSupported()) return { unsupported: true }
      const video = document.createElement('video')
      video.muted = true
      document.body.append(video)
      const errors = []
      const player = window.mpegts.createPlayer({ type: 'mpegts', isLive: true, url }, { enableWorker: false })
      player.on(window.mpegts.Events.ERROR, (type, detail, info) => errors.push(`${type}/${detail}: ${info?.msg ?? ''}`))
      player.attachMediaElement(video)
      player.load()
      const started = performance.now()
      video.play().catch(() => {})
      const canvas = document.createElement('canvas')
      const lit = () => {
        if (!video.videoWidth) return 0
        canvas.width = 32
        canvas.height = 18
        const context = canvas.getContext('2d')
        context.drawImage(video, 0, 0, 32, 18)
        const data = context.getImageData(0, 0, 32, 18).data
        let sum = 0
        for (let i = 0; i < data.length; i += 4) sum += data[i] + data[i + 1] + data[i + 2]
        return sum
      }
      const samples = []
      let began = null
      while (performance.now() - started < (20 + seconds) * 1000) {
        await new Promise((r) => setTimeout(r, 250))
        const now = Number(video.currentTime.toFixed(3))
        samples.push(now)
        if (began === null && now > 0) began = performance.now()
        if (began !== null && performance.now() - began >= seconds * 1000) break
      }
      const quality = video.getVideoPlaybackQuality()
      const out = {
        samples,
        elapsed: began === null ? 0 : (performance.now() - began) / 1000,
        firstPicture: began === null ? null : (began - started) / 1000,
        decoded: quality.totalVideoFrames,
        dropped: quality.droppedVideoFrames,
        size: [video.videoWidth, video.videoHeight],
        lit: lit(),
        errors,
        error: video.error ? { code: video.error.code, message: video.error.message } : null,
        paused: video.paused,
      }
      player.destroy()
      return out
    },
    { url, seconds },
  )
} finally {
  await browser.close()
}
if (result.unsupported) {
  console.log(JSON.stringify(result))
  process.exit(1)
}
const last = result.samples[result.samples.length - 1] ?? 0
const first = result.samples.find((s) => s > 0) ?? 0
// Time ran about as fast as the wall clock once the picture began, never back.
const advanced =
  result.elapsed > 0 &&
  last - first > 0.7 * result.elapsed &&
  result.samples.every((s, i, a) => i === 0 || s >= a[i - 1])
result.played = !result.error && result.errors.length === 0 && advanced && result.decoded > 0 && result.lit > 0
console.log(JSON.stringify(result))
process.exit(result.played ? 0 : 1)

// `GET /api/stream.aac` in a real browser (headless Edge through Playwright): an
// <audio> element given the address plays the endless ADTS body, its
// currentTime advancing as fast as the wall clock with no stall and no error
// (Chrome and Edge play ADTS; nothing is buffered up front). Run by hand or by
// the ignored `edge_plays_stream_aac` test of apps/oxrtc/tests/stream_aac.rs:
//
//   node crates/api/tests/browser/stream_aac.mjs <url of stream.aac> [seconds]
//
// Prints one JSON line (the element's state at the start and the end, the
// samples of currentTime) and exits 0 when the sound played, 1 when it did not.
// Playwright comes from the openIVR frontend's node_modules
// (OXRTC_PLAYWRIGHT_FROM names another package.json); OXRTC_BROWSER_CHANNEL
// picks the browser (msedge by default, chromium, chrome).
import { createRequire } from 'node:module'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const from =
  process.env.OXRTC_PLAYWRIGHT_FROM || join(here, '..', '..', '..', '..', '..', 'openIVR', 'frontend', 'package.json')
const require = createRequire(from)
const { chromium } = require('playwright')

const url = process.argv[2]
const seconds = Number(process.argv[3] || 5)
if (!url) {
  console.error('usage: node stream_aac.mjs <url of stream.aac> [seconds]')
  process.exit(2)
}
const channel = process.env.OXRTC_BROWSER_CHANNEL === 'chromium' ? undefined : process.env.OXRTC_BROWSER_CHANNEL || 'msedge'
const browser = await chromium.launch({ channel, headless: true, args: ['--autoplay-policy=no-user-gesture-required'] })
let result
try {
  const page = await browser.newPage()
  result = await page.evaluate(
    async ({ url, seconds }) => {
      const audio = document.createElement('audio')
      audio.muted = true
      audio.src = url
      document.body.append(audio)
      const started = performance.now()
      let playing = null
      const promise = audio.play().then(() => (playing = (performance.now() - started) / 1000))
      promise.catch(() => {})
      // Chrome reads a good part of an ADTS stream before its first sound
      // (its demuxer probes), so a slow sound takes seconds to start: wait up
      // to ten seconds for time to run, then watch it for `seconds`.
      const samples = []
      let began = null
      while (performance.now() - started < (10 + seconds) * 1000) {
        await new Promise((r) => setTimeout(r, 250))
        const now = Number(audio.currentTime.toFixed(3))
        samples.push(now)
        if (began === null && now > 0) began = performance.now()
        if (began !== null && performance.now() - began >= seconds * 1000) break
      }
      const elapsed = began === null ? 0 : (performance.now() - began) / 1000
      const firstSound = began === null ? null : (began - started) / 1000
      return {
        samples,
        elapsed,
        firstSound,
        playPromiseAt: playing,
        error: audio.error ? { code: audio.error.code, message: audio.error.message } : null,
        readyState: audio.readyState,
        paused: audio.paused,
        duration: String(audio.duration),
      }
    },
    { url, seconds },
  )
} finally {
  await browser.close()
}
const last = result.samples[result.samples.length - 1] ?? 0
const first = result.samples.find((s) => s > 0) ?? 0
// The sound ran about as fast as the wall clock once it began, and never back.
const advanced =
  result.elapsed > 0 &&
  last - first > 0.8 * result.elapsed &&
  result.samples.every((s, i, a) => i === 0 || s >= a[i - 1])
result.played = !result.error && !result.paused && advanced
console.log(JSON.stringify(result))
process.exit(result.played ? 0 : 1)

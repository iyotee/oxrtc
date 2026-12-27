// The browser's WHIP publisher (crates/api/src/web/whip.js, whip_parts.js) in a
// real browser (headless Edge, fake camera and microphone), proven against a
// server's own endpoint:
//
//   node whip_publisher.mjs go2rtc   <go2rtc.exe>
//   node whip_publisher.mjs mediamtx <mediamtx.exe>
//
// The script starts the reference on free loopback ports, opens a page of its
// own origin and INJECTS the two files into it, so the same code is proven
// against both (oxrtc's own page is proven by whip_publish_page.mjs). It
// publishes, and reads the server's own listing of what arrived: connect time,
// bytes growing, the codec each choice of the page's codec list sends, a bit
// rate cap that holds, a stop that removes the session, and a session ended by
// the server that is dialled again. Prints one JSON object (the rows) and exits
// 0 when every check held. Playwright comes from the openIVR frontend's
// node_modules (OXRTC_PLAYWRIGHT_FROM names another package.json).
import { createRequire } from 'node:module'
import { existsSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { startReference } from './whip_servers.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const web = join(here, '..', '..', 'src', 'web')
// openIVR's frontend sits beside the repository (or beside the folder of lanes' clones).
const from =
  process.env.OXRTC_PLAYWRIGHT_FROM ||
  ['..', '..', '..', '..', '..'].map((_, i) => join(here, ...Array(i + 4).fill('..'), 'openIVR', 'frontend', 'package.json')).find(existsSync)
const { chromium } = createRequire(from)('playwright')
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const [kind, arg] = process.argv.slice(2)
if (!['go2rtc', 'mediamtx'].includes(kind) || !arg) {
  console.error('usage: node whip_publisher.mjs go2rtc|mediamtx <exe>')
  process.exit(2)
}
const channel = process.env.OXRTC_BROWSER_CHANNEL === 'chromium' ? undefined : process.env.OXRTC_BROWSER_CHANNEL || 'msedge'
const rows = { server: kind, checks: [] }
const check = (name, ok, detail) => {
  console.error(`${ok ? 'ok  ' : 'FAIL'} ${name}${detail ? ' - ' + detail : ''}`)
  rows.checks.push({ name, ok: !!ok, detail })
  if (!ok) process.exitCode = 1
}

console.error('starting', kind)
const server = await startReference(kind, arg)
console.error('started', server.base)
const browser = await chromium.launch({
  channel,
  headless: true,
  args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required'],
})
try {
  const context = await browser.newContext({ permissions: ['camera', 'microphone'] })
  const page = await context.newPage()
  page.on('console', (m) => console.error('  [page]', m.text()))
  page.on('pageerror', (e) => check('no page error', false, String(e)))
  console.error('goto', server.page)
  await page.goto(server.page, { waitUntil: 'domcontentloaded' })
  console.error('loaded')
  await page.addScriptTag({ content: readFileSync(join(web, 'whip_parts.js'), 'utf8') })
  await page.addScriptTag({ content: readFileSync(join(web, 'whip.js'), 'utf8') })
  await page.evaluate(() => {
    window.__log = []
    window.__stream = null
    window.__make = async (endpoint, options) => {
      window.__stream = window.__stream || (await navigator.mediaDevices.getUserMedia({ video: { width: 640, height: 480 }, audio: true }))
      window.__log.length = 0
      window.__pub = new OXWhip.WhipPublisher(endpoint, {
        ...options,
        onstate: (state, detail) => { console.log('state', state, detail); window.__log.push([Math.round(performance.now()), state, detail]) },
        onerror: (error) => window.__log.push([Math.round(performance.now()), 'error', error.message]),
      })
      return window.__pub
    }
  })

  /** Publishes for `ms` and reads what the server received and what the page measured. */
  async function session(options, ms = 6000) {
    const before = await server.listing()
    const begun = Date.now()
    const outcome = await page.evaluate(async ({ endpoint, options }) => {
      const publisher = await window.__make(endpoint, options)
      try {
        await publisher.start(window.__stream)
        return { ok: true, timing: publisher.timing, rejected: publisher.rejected }
      } catch (error) {
        return { ok: false, message: error.message, status: error.status, hint: error.hint }
      }
    }, { endpoint: server.endpoint, options })
    const connectMs = Date.now() - begun
    if (!outcome.ok) return { ...outcome, connectMs }
    await sleep(ms - 2000)
    await page.evaluate(() => window.__pub.stats())
    await sleep(2000)
    const stats = await page.evaluate(() => window.__pub.stats())
    const after = await server.listing()
    return { ...outcome, connectMs, stats, grown: after.bytes - before.bytes, producers: after.producers }
  }
  const stop = () => page.evaluate(() => window.__pub.stop())

  // 1. connect, media on the server, the page's own numbers
  const plain = await session({ video: { codec: 'video/H264' } })
  check('H.264 publishes', plain.ok, plain.message)
  // The exchange is the server's (MediaMTX gathers its own candidates for seconds when its STUN server is
// unreachable); the page's own part is the gathering before the POST and the media path after it.
check('the page gathers within its cap and the media path comes up in under 2 s', plain.ok && plain.timing.gather <= 2500 && plain.timing.media < 2000, JSON.stringify(plain.timing))
  check('bytes grow on the server', plain.grown > 20000, `${plain.grown} bytes in 6 s`)
  check('one producer listed', plain.producers === 1, `producers ${plain.producers}`)
  check('stats name the codec and the picture', plain.stats && plain.stats.video && /h264/i.test(plain.stats.video.codec) && plain.stats.video.width === 640,
    JSON.stringify(plain.stats && plain.stats.video))
  rows.connect = { timing: plain.timing, stats: plain.stats }

  // 2. a stop deletes the session
  await stop()
  await sleep(1500)
  const gone = await server.listing()
  check('stop removes the producer', gone.producers === 0, `producers ${gone.producers}`)

  // 3. every codec the page lists
  const choices = await page.evaluate(() => OXWhip.codecChoices('video').map((c) => c.mime))
  rows.codecs = {}
  for (const mime of choices) {
    const result = await session({ video: { codec: mime } }, 5000)
    rows.codecs[mime] = result.ok
      ? { sent: result.stats && result.stats.video && result.stats.video.codec, grown: result.grown }
      : { refused: result.message }
    if (result.ok) {
      const want = mime.split('/')[1]
      const sent = result.stats && result.stats.video && result.stats.video.codec.toLowerCase()
      // A codec the server cannot read is answered with its picture turned down: the page must say so.
      check(`${mime}: sent as chosen, or turned down and said so`, sent === want.toLowerCase() || result.rejected.includes('video'), JSON.stringify({ ...rows.codecs[mime], rejected: result.rejected }))
      await stop()
      await sleep(1000)
    } else {
      // A server that cannot read the codec says so; the page shows that.
      check(`${mime} refused with a reason`, !!result.message, result.message)
    }
  }

  // 4. a bit rate cap holds (setParameters, not an SDP rewrite)
  const free = await session({ video: { codec: 'video/H264' } }, 6000)
  await stop()
  await sleep(1000)
  const capped = await session({ video: { codec: 'video/H264', maxBitrate: 150000 } }, 8000)
  check('bit rate cap lowers the rate', capped.ok && capped.stats.video.kbps < Math.max(free.stats.video.kbps * 0.8, 250),
    `free ${free.stats.video.kbps} kbit/s, capped ${capped.stats.video.kbps} kbit/s`)
  rows.bitrate = { free: free.stats.video.kbps, capped: capped.stats.video.kbps }

  // 5. a session the server ends is dialled again, the same stream, never two at once
  await page.evaluate(() => { window.__log.length = 0 })
  // The server ends it: the session's own address deleted from outside the page.
  const resource = await page.evaluate(() => window.__pub.resource)
  check('the session has an address to delete', !!resource, resource)
  await fetch(resource, { method: 'DELETE' })
  await sleep(500)
  const resumed = await page.evaluate(async () => {
    const end = Date.now() + 45000
    while (Date.now() < end) {
      if (window.__pub.state === 'publishing' && window.__log.some((e) => e[1] === 'retrying')) return { ok: true, log: window.__log }
      await new Promise((r) => setTimeout(r, 250))
    }
    return { ok: false, log: window.__log }
  })
  check('a session the server ended is dialled again', resumed.ok, JSON.stringify(resumed.log))
  await sleep(1500)
  check('one producer after the retry', (await server.listing()).producers === 1)
  await stop()
} catch (error) {
  check('the run', false, String((error && error.stack) || error))
} finally {
  await browser.close()
  await server.stop()
}
console.log(JSON.stringify(rows, null, 1))

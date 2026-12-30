// Opens every web page under a base URL and a path prefix (an app's Ingress) in
// headless Edge through Playwright, and reports what a user would hit: console
// errors, page errors, failed requests, answers of 400 and more, and a request
// that leaves the prefix (an absolute URL: it works on a LAN port and breaks
// under Ingress). With `--video`, the stream page must play that stream.
//
//   node edge_pages.mjs <playwright dir> <run.json> <out dir> [--video cam]
//
// <run.json> is what `run_app.py up --result` wrote:
// {"base_url", "prefix", "username"?, "password"?}
import fs from 'node:fs'
import path from 'node:path'
import { createRequire } from 'node:module'

// Every HTML page `crates/api/src/web.rs` serves (scripts/tests holds the two together).
const PAGES = [
  'index.html', 'stream.html', 'links.html', 'add.html', 'config.html', 'log.html', 'net.html',
  'hooks.html', 'paths.html', 'recordings.html', 'publish.html', 'webrtc.html', 'login.html',
]
// Refusals a page asks for and explains, so no fault: the add page asks for the
// file list to know whether to offer it (403 unless ffmpeg.allow_files is set).
const EXPECTED = [{ page: 'add.html', status: 403, path: '/api/ffmpeg/files' }]
// Pages that show one stream.
const WITH_STREAM = ['stream.html', 'links.html', 'webrtc.html']

const [playwrightDir, runFile, out, ...rest] = process.argv.slice(2)
if (!playwrightDir || !runFile || !out) throw new Error('usage: edge_pages.mjs <playwright dir> <run.json> <out dir> [--video NAME]')
const video = rest[0] === '--video' ? rest[1] : null
const run = JSON.parse(fs.readFileSync(runFile, 'utf8'))
const { chromium } = createRequire(import.meta.url)(playwrightDir)
fs.mkdirSync(out, { recursive: true })

const origin = new URL(run.base_url).host
const under = run.prefix + '/'
const sleep = ms => new Promise(r => setTimeout(r, ms))

const browser = await chromium.launch({ channel: 'msedge', headless: true, args: ['--autoplay-policy=no-user-gesture-required'] })
const context = await browser.newContext({
  viewport: { width: 1280, height: 800 },
  httpCredentials: run.username ? { username: run.username, password: run.password } : undefined,
})
const results = []
let failed = 0
for (const name of PAGES) {
  const page = await context.newPage()
  const problems = new Set()
  const seen = url => {
    const u = new URL(url)
    if (u.host === origin && !u.pathname.startsWith(under)) problems.add(`request outside the prefix: ${u.pathname}`)
  }
  const expected = (status, url) => EXPECTED.some(e => e.page === name && e.status === status && new URL(url).pathname === run.prefix + e.path)
  page.on('console', m => {
    // The browser's own note about a refused request names it in the location.
    const note = /Failed to load resource.*\b(\d{3})\b/.exec(m.text())
    if (m.type() === 'error' && !(note && expected(Number(note[1]), m.location().url))) problems.add(`console: ${m.text()}`)
  })
  page.on('pageerror', e => problems.add(`page error: ${e.message}`))
  page.on('request', r => seen(r.url()))
  page.on('websocket', ws => seen(ws.url()))
  page.on('requestfailed', r => {
    const why = r.failure()?.errorText ?? ''
    if (why !== 'net::ERR_ABORTED') problems.add(`failed: ${new URL(r.url()).pathname} ${why}`)
  })
  page.on('response', r => {
    // A 401 that the browser answers with the credential is the protocol, not a fault.
    if (r.status() >= 400 && !(r.status() === 401 && run.username) && !expected(r.status(), r.url())) problems.add(`${r.status()} ${new URL(r.url()).pathname}`)
  })
  const stream = video ?? 'cam'
  const query = WITH_STREAM.includes(name) ? `?src=${encodeURIComponent(stream)}` : ''
  let playing = null
  try {
    await page.goto(run.base_url + under + name + query, { waitUntil: 'load', timeout: 30000 })
    await sleep(3000)
    // Links of the page's own navigation must stay under the prefix too.
    const links = await page.$$eval('a[href]', a => a.map(e => e.href))
    for (const link of links) seen(link)
    if (video && name === 'stream.html') {
      const read = () => page.$$eval('video', v => v.map(e => ({ width: e.videoWidth, time: e.currentTime })))
      const first = await read()
      await sleep(3000)
      const second = await read()
      playing = second.some((e, i) => e.width > 0 && e.time > (first[i]?.time ?? 0))
      if (!playing) problems.add(`no video plays: ${JSON.stringify(second)}`)
    }
    await page.screenshot({ path: path.join(out, name.replace('.html', '.png')) })
  } catch (error) {
    problems.add(`did not open: ${error.message.split('\n')[0]}`)
  }
  await page.close()
  const list = [...problems]
  if (list.length) failed++
  results.push({ page: name, playing, problems: list })
  console.log(`${list.length ? 'FAIL' : 'PASS'} ${name}${playing ? ' (video plays)' : ''}${list.length ? '\n  ' + list.join('\n  ') : ''}`)
}
await browser.close()
fs.writeFileSync(path.join(out, 'pages.json'), JSON.stringify(results, null, 2))
console.log(`${PAGES.length - failed} of ${PAGES.length} pages without a problem`)
process.exit(failed ? 1 : 0)

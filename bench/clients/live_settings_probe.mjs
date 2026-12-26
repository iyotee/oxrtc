// F22RL3 real-browser proof: the API's settings change while the server runs, seen from headless Edge.
//
// Usage: node live_settings_probe.mjs <oxrtc binary> <out.json>
//
// A real oxrtc on a file with `api.token`, logged in through the real login page (D58); the file is then
// rewritten and `POST /api/reload` asked, and the page's next request, the login page and a page of ANOTHER
// origin (a second server on another port: the CORS rule of D54/D59) are asked again. Prints and writes
// one record per step: { step, expected, got, ok }. Exits 1 when a step is not what it should be.
import { createRequire } from 'node:module'
import { spawn } from 'node:child_process'
import { createServer } from 'node:http'
import { createSocket } from 'node:dgram'
import { createServer as tcp } from 'node:net'
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { playwrightFrom } from './playwright_from.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const pw = createRequire(playwrightFrom(here))('playwright')
const [binary, outPath] = process.argv.slice(2)
const FORBIDDEN = new Set([1984, 8554, 8555, 7998, 7999, 8000, 8443, 11984, 18554, 18555, 18998, 21984, 28554])

function probe() {
  return new Promise((resolve, reject) => {
    const server = tcp()
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address()
      server.close(() => {
        const udp = createSocket('udp4')
        udp.once('error', () => resolve(probe()))
        udp.bind(port, '127.0.0.1', () => udp.close(() => resolve(FORBIDDEN.has(port) ? probe() : port)))
      })
    })
    server.once('error', reject)
  })
}

const [api, rtsp, webrtc, other] = [await probe(), await probe(), await probe(), await probe()]
const dir = mkdtempSync(join(tmpdir(), 'oxrtc-rl3-'))
const file = join(dir, 'oxrtc.yaml')
const text = (token, origin) =>
  `api:\n  listen: "127.0.0.1:${api}"\n  token: "${token}"\n  allow_reload: true\n${origin ? `  origin: ["${origin}"]\n` : ''}` +
  `rtsp:\n  listen: "127.0.0.1:${rtsp}"\nwebrtc:\n  listen: "127.0.0.1:${webrtc}"\n  candidates: []\n` +
  `app:\n  watch: false\n  reload_min_interval_ms: 0\n`
writeFileSync(file, text('token-one', ''))

const records = []
const check = (step, expected, got) => {
  const ok = JSON.stringify(expected) === JSON.stringify(got)
  records.push({ step, expected, got, ok })
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${step}: expected ${JSON.stringify(expected)} got ${JSON.stringify(got)}`)
}

const child = spawn(binary, ['-c', file], { stdio: 'ignore' })
const base = `http://127.0.0.1:${api}`
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
for (let i = 0; i < 100; i++) {
  try {
    await fetch(`${base}/api/login`)
    break
  } catch {
    await sleep(100)
  }
}

// A page of another origin: it reads the API with a bearer token, which the browser lets through only when the
// API says that page's origin is allowed.
const pageServer = createServer((_, res) => res.end('<!doctype html><title>other</title>')).listen(other, '127.0.0.1')
const otherOrigin = `http://127.0.0.1:${other}`

const reload = async (token) => {
  const r = await fetch(`${base}/api/reload`, { method: 'POST', headers: { authorization: `Bearer ${token}` } })
  return { status: r.status, report: await r.json() }
}

let browser
try {
  browser = await pw.chromium.launch({ channel: 'msedge', headless: true })
  const context = await browser.newContext()
  const page = await context.newPage()
  // The browser context's own cookie jar, asked from outside the page: the page may be navigating after a login.
  const streams = async () => (await context.request.get(`${base}/api/streams`)).status()
  const login = async (token) => {
    await page.goto(`${base}/login.html`)
    await page.fill('#token', token)
    await Promise.all([page.waitForResponse((r) => r.url().endsWith('/api/login')), page.click('#submit')])
    await sleep(500)
    return streams()
  }

  check('a page without a session is refused', 401, await (async () => { await page.goto(`${base}/login.html`); return streams() })())
  check('the login page takes the token', 200, await login('token-one'))

  // (1) the token changes: the session of the old one ends, the login takes the new one.
  writeFileSync(file, text('token-two', ''))
  const first = await reload('token-one')
  check('the reload applies api.token', true, first.report.applied.includes('api.token'))
  check('the next request of the old session', 401, await streams())
  check('the old token is refused at the login page', 401, await (async () => { await page.goto(`${base}/login.html`); await page.fill('#token', 'token-one'); const [r] = await Promise.all([page.waitForResponse((x) => x.url().endsWith('/api/login')), page.click('#submit')]); return r.status() })())
  check('the new token is taken at the login page', 200, await login('token-two'))

  // (2) api.origin: a page of another origin is refused, then allowed after a reload, then refused again.
  const cross = async () => {
    const foreign = await context.newPage()
    await foreign.goto(otherOrigin)
    const got = await foreign.evaluate(async (url) => {
      try {
        const r = await fetch(url, { headers: { authorization: 'Bearer token-two' } })
        return r.status
      } catch (e) {
        return 'blocked'
      }
    }, `${base}/api/streams`)
    await foreign.close()
    return got
  }
  check('a page of another origin is refused', 'blocked', await cross())
  writeFileSync(file, text('token-two', otherOrigin))
  const allowed = await reload('token-two')
  check('the reload applies api.origin', true, allowed.report.applied.includes('api.origin'))
  check('the same page is allowed after the reload', 200, await cross())
  writeFileSync(file, text('token-two', ''))
  await reload('token-two')
  check('and refused again when the key goes', 'blocked', await cross())
} finally {
  if (browser) await browser.close()
  pageServer.close()
  child.kill()
  await sleep(300)
  rmSync(dir, { recursive: true, force: true })
}
if (outPath) writeFileSync(outPath, JSON.stringify(records, null, 2))
process.exit(records.every((r) => r.ok) && records.length > 0 ? 0 : 1)

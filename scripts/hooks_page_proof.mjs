// The hooks page in a real browser (F23 HKB2): headless Edge through Playwright
// against the real API router and web interface (the `hooks_page_stand_in`
// example: a stand-in engine that makes REAL HTTP requests), a real sink and a
// closed port. Reads the page's own words, saves a screenshot of every tab.
//
//   node scripts/hooks_page_proof.mjs <stand-in exe> <playwright dir> <out dir>
//
// The playwright dir is a `node_modules/playwright` (openIVR's frontend has one).
import { spawn } from 'node:child_process'
import http from 'node:http'
import net from 'node:net'
import fs from 'node:fs'
import { createRequire } from 'node:module'

const [exe, playwrightDir, out] = process.argv.slice(2)
if (!exe || !playwrightDir || !out) throw new Error('usage: hooks_page_proof.mjs <exe> <playwright dir> <out dir>')
const { chromium } = createRequire(import.meta.url)(playwrightDir)
fs.mkdirSync(out, { recursive: true })
const sleep = ms => new Promise(r => setTimeout(r, ms))
const TOKEN = 'proof-token-' + Math.random().toString(16).slice(2)
const checks = []
const check = (name, ok, detail = '') => { checks.push({ name, ok }); console.log((ok ? 'PASS ' : 'FAIL ') + name + (detail ? ' - ' + detail : '')) }

const received = []
const sink = http.createServer((req, res) => {
  let body = ''
  req.on('data', c => { body += c })
  req.on('end', () => { received.push({ url: req.url, body }); const answer = '<img src=x onerror="document.title=1">receiver words'
    res.writeHead(200, { 'Content-Type': 'text/html', 'Content-Length': Buffer.byteLength(answer) }).end(answer)
  })
})
await new Promise(r => sink.listen(0, '127.0.0.1', r))
const sinkPort = sink.address().port
const closed = await new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)) }) })

const server = spawn(exe, [TOKEN, `sink=http://127.0.0.1:${sinkPort}/hook/secret-path`, `dead=http://127.0.0.1:${closed}/hook`], { stdio: ['pipe', 'pipe', 'inherit'] })
const base = await new Promise((resolve, reject) => {
  let text = ''
  server.stdout.on('data', c => { text += c; const m = /listening (\S+)/.exec(text); if (m) resolve('http://' + m[1]) })
  server.on('exit', code => reject(new Error('stand-in exited ' + code)))
  setTimeout(() => reject(new Error('stand-in did not start')), 60000)
})

const browser = await chromium.launch({ channel: 'msedge', headless: true })
const errors = []
try {
  const page = await (await browser.newContext({ viewport: { width: 1280, height: 900 } })).newPage()
  page.on('console', m => { if (m.type() === 'error') errors.push(m.text()) })
  page.on('pageerror', e => errors.push(String(e)))

  // The token-only login: the page sends the visitor to the login page, the token is typed once.
  await page.goto(base + '/hooks.html')
  await page.waitForURL(/login\.html/)
  await page.fill('#token', TOKEN)
  await page.click('#submit')
  await page.waitForURL(url => url.pathname.endsWith('/hooks.html'))
  check('token-only login lands on the hooks page', (await page.locator('h1').textContent()) === 'Hooks')
  check('the menu links to the hooks page and marks it', (await page.locator('header.top nav a[aria-current="page"]').textContent()) === 'Hooks')

  await page.waitForSelector('table.hooks tbody tr')
  const shot = async name => page.screenshot({ path: `${out}/${name}.png`, fullPage: true })
  const rows = await page.locator('table.hooks tbody tr').count()
  check('Endpoints lists both endpoints', rows === 2, 'rows=' + rows)
  const text = await page.locator('#panel-endpoints').innerText()
  check('the URL is cut to its host (no path)', text.includes(`127.0.0.1:${sinkPort}`) && !text.includes('secret-path'))
  await shot('1-endpoints')

  // Test: the delivery arrives at the sink and is in Deliveries within 2 s.
  await page.click('#tab-test')
  await page.selectOption('#t-endpoint', 'sink')
  await page.selectOption('#t-event', 'reader.started')
  await page.fill('#t-stream', 'cam1')
  await page.click('#panel-test button.primary')
  await page.waitForSelector('#test-result .notice.ok')
  check('the sink received the test event', received.length === 1 && received[0].body.includes('reader.started') && received[0].url === '/hook/secret-path', JSON.stringify(received.map(r => r.url)))
  await shot('4-test')
  await page.click('#tab-deliveries')
  const started = Date.now()
  await page.waitForSelector('#deliveries tr', { timeout: 2500 })
  check('the delivery shows in Deliveries within 2 s', Date.now() - started < 2500, (Date.now() - started) + ' ms')
  const delivery = await page.locator('#deliveries tr').first().innerText()
  check('the row names the endpoint, event and outcome', /sink/.test(delivery) && /reader\.started/.test(delivery) && /delivered/.test(delivery) && /200/.test(delivery), delivery.replace(/\s+/g, ' '))
  await page.locator('#deliveries details summary').first().click()
  const shown = await page.locator('#deliveries pre.excerpt').first().innerText()
  check('a receiver\'s markup is shown as text and does not run', shown.includes('<img src=x') && (await page.locator('#deliveries img').count()) === 0 && (await page.title()) === 'Hooks - oxrtc', shown)
  await shot('2-deliveries')

  // An endpoint aimed at a closed port: three failures in a row make it suspect, with its class.
  await page.click('#tab-test')
  await page.selectOption('#t-endpoint', 'dead')
  for (let i = 0; i < 3; i++) {
    await sleep(1100)
    await page.click('#panel-test button.primary')
    await page.waitForSelector('#test-result .notice.bad')
    await page.waitForFunction(() => !document.querySelector('#panel-test button.primary').disabled)
  }
  await page.click('#tab-endpoints')
  await page.waitForSelector('table.hooks tr.suspect', { timeout: 4000 })
  const suspect = await page.locator('table.hooks tr.suspect').innerText()
  check('the dead endpoint shows suspect and its error class', /suspect/.test(suspect) && /connect/.test(suspect), suspect.replace(/\s+/g, ' '))
  await shot('1b-endpoints-suspect')

  // Filters of Deliveries.
  await page.click('#tab-deliveries')
  await page.selectOption('#f-outcome', 'failed')
  await sleep(300)
  const failed = await page.locator('#deliveries tr').count()
  check('the outcome filter keeps the failed deliveries only', failed === 3, 'rows=' + failed)

  await page.click('#tab-catalogue')
  const catalogue = await page.locator('#panel-catalogue').innerText()
  check('Catalogue shows the MediaMTX equivalents and a not-yet-fired event', /runOnRead/.test(catalogue) && /not yet fired/.test(catalogue))
  await shot('3-catalogue')

  // The keyboard: arrows move between tabs.
  await page.focus('#tab-catalogue')
  await page.keyboard.press('ArrowRight')
  check('ArrowRight moves to the next tab', (await page.getAttribute('#tab-test', 'aria-selected')) === 'true')

  // A phone's width, dark mode.
  await page.setViewportSize({ width: 390, height: 800 })
  await page.emulateMedia({ colorScheme: 'dark' })
  await page.click('#tab-endpoints')
  await sleep(300)
  await shot('5-phone-dark')
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth + 1)
  check('no horizontal overflow at 390 px', !overflow)

  check('no console error', errors.length === 0, errors.join(' | '))
} finally {
  await browser.close()
  server.stdin.end()
  sink.close()
  await sleep(300)
  server.kill()
}
const failed = checks.filter(c => !c.ok).length
console.log(`${checks.length - failed}/${checks.length} checks passed`)
process.exit(failed ? 1 : 0)

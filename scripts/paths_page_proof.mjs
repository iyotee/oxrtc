// The paths page in a real browser (N-PATHS-REGEX PA3): headless Edge through
// Playwright against the real `oxrtc` binary started on a file of twelve
// `paths:` entries (the golden configuration B of
// `crates/core/tests/data/find_golden.tsv`, whose answers were read from MediaMTX
// 1.21.3's `confName`). It checks, in the page's own words:
//   * the table lists the file's entries in lookup order;
//   * the "Test a name" box returns the entry MediaMTX chose for 40 names of the
//     golden (and explains a name no entry covers);
//   * an entry added through the page is found, edited (one source, a list, none),
//     then deleted again;
//   * the keyboard alone drives the box; no console error; no request to
//     another origin; a phone's width does not overflow; the page is 404 when
//     `api.web_ui` is false.
//
//   node scripts/paths_page_proof.mjs <oxrtc exe> <playwright dir> <out dir>
//
// The playwright dir is a `node_modules/playwright` (openIVR's frontend has one).
import { spawn } from 'node:child_process'
import net from 'node:net'
import dgram from 'node:dgram'
import fs from 'node:fs'
import path from 'node:path'
import { createRequire } from 'node:module'
import { fileURLToPath } from 'node:url'

const [exe, playwrightDir, out] = process.argv.slice(2)
if (!exe || !playwrightDir || !out) throw new Error('usage: paths_page_proof.mjs <exe> <playwright dir> <out dir>')
const { chromium } = createRequire(import.meta.url)(playwrightDir)
fs.mkdirSync(out, { recursive: true })
const sleep = ms => new Promise(r => setTimeout(r, ms))
const here = path.dirname(fileURLToPath(import.meta.url))
const TOKEN = 'proof-token-' + Math.random().toString(16).slice(2)
const checks = []
const check = (name, ok, detail = '') => { checks.push({ name, ok }); console.log((ok ? 'PASS ' : 'FAIL ') + name + (detail ? ' - ' + detail : '')) }

// A port free for TCP and UDP both, probed just before use.
async function freePort() {
  for (let i = 0; i < 50; i++) {
    const tcp = await new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)) }) })
    const free = await new Promise(r => { const u = dgram.createSocket('udp4'); u.once('error', () => r(false)); u.bind(tcp, '127.0.0.1', () => u.close(() => r(true))) })
    if (free) return tcp
  }
  throw new Error('no free port')
}

const golden = fs.readFileSync(path.join(here, '..', 'crates/core/tests/data/find_golden.tsv'), 'utf8').split('\n').filter(Boolean).map(l => l.split('\t'))
const keys = golden.filter(f => f[0] === '#entry' && f[1] === 'B').map(f => f[2])
const answers = golden.filter(f => f[0] === 'B')
const quote = s => "'" + s.replace(/'/g, "''") + "'"

async function start(webUi) {
  const api = await freePort(), rtsp = await freePort(), webrtc = await freePort()
  const dir = fs.mkdtempSync(path.join(out, 'run-'))
  const file = path.join(dir, 'oxrtc.yaml')
  fs.writeFileSync(file, [
    'api:', `  listen: 127.0.0.1:${api}`, `  token: ${TOKEN}`, '  allow_path_changes: true', `  web_ui: ${webUi}`,
    'rtsp:', `  listen: 127.0.0.1:${rtsp}`, 'webrtc:', `  listen: 127.0.0.1:${webrtc}`,
    'paths:', ...keys.map(k => `  ${quote(k)}:`), '',
  ].join('\n'))
  const child = spawn(exe, ['-c', file], { stdio: ['pipe', 'ignore', 'inherit'] })
  const base = `http://127.0.0.1:${api}`
  for (let i = 0; i < 200; i++) {
    try { const r = await fetch(base + '/api', { headers: { Authorization: 'Bearer ' + TOKEN } }); if (r.ok) return { child, base } } catch { /* not yet */ }
    await sleep(150)
  }
  child.kill()
  throw new Error('oxrtc did not answer')
}

const server = await start(true)
const browser = await chromium.launch({ channel: 'msedge', headless: true })
const errors = [], foreign = []
try {
  const page = await (await browser.newContext({ viewport: { width: 1280, height: 900 } })).newPage()
  page.on('console', m => { if (m.type() === 'error') errors.push(m.text()) })
  page.on('pageerror', e => errors.push(String(e)))
  page.on('request', r => { if (!r.url().startsWith(server.base) && !r.url().startsWith('data:') && !r.url().startsWith('blob:')) foreign.push(r.url()) })
  const shot = name => page.screenshot({ path: `${out}/${name}.png`, fullPage: true })

  await page.goto(server.base + '/paths.html')
  await page.waitForURL(/login\.html/)
  await page.fill('#token', TOKEN)
  await page.click('#submit')
  await page.waitForURL(u => u.pathname.endsWith('/paths.html'))
  check('the token is typed once and lands on the paths page', (await page.locator('h1').textContent()) === 'Paths')
  check('the menu marks the page', (await page.locator('header.top nav a[aria-current="page"]').textContent()) === 'Paths')

  await page.waitForSelector('section table tbody tr')
  const listed = await page.locator('section table').first().locator('tbody tr td:nth-child(2)').allInnerTexts()
  const patterns = keys.filter(k => k.startsWith('~')).sort()
  const exact = keys.filter(k => !k.startsWith('~') && !['all', 'all_others'].includes(k))
  const alias = keys.filter(k => ['all', 'all_others'].includes(k))
  const want = [...exact.sort(), ...patterns, ...(alias.length ? ['all_others'] : [])]
  check('the table lists the file entries in lookup order', JSON.stringify(listed) === JSON.stringify(want), `got ${listed.length}, want ${want.length}`)
  await shot('1-table')

  // 40 names of the golden, typed into the box and sent with Enter (the keyboard alone).
  const sample = answers.filter((_, i) => i % Math.max(1, Math.floor(answers.length / 40)) === 0).slice(0, 40)
  let same = 0
  const wrong = []
  for (const [, name, expected] of sample) {
    await page.fill('#test-name', name)
    await page.focus('#test-name')
    await page.keyboard.press('Enter')
    await page.waitForFunction(n => [...document.querySelectorAll('code.asked')].some(c => c.textContent === n), name)
    const entries = await page.locator('code.entry').allInnerTexts()
    const got = entries[0] || '-'
    if (got === expected) same++
    else wrong.push(`${JSON.stringify(name)}: MediaMTX ${expected}, page ${got}`)
  }
  check(`the box returns MediaMTX's entry for ${sample.length} names of the golden`, same === sample.length, wrong.join(' | '))
  await page.fill('#test-name', 'not a name')
  await page.keyboard.press('Enter')
  await page.waitForSelector('.notice.bad')
  const refusal = await page.locator('.notice.bad').first().innerText()
  check('a refused name is explained', /bad_name/.test(refusal), refusal.replace(/\s+/g, ' '))
  await shot('2-test')

  // Add an entry through the page, find a name by it, delete it again.
  await page.focus('button.primary:has-text("Add an entry")')
  await page.keyboard.press('Enter')
  check('the add form takes the focus', (await page.evaluate(() => document.activeElement && document.activeElement.id)) === 'edit-key')
  await page.fill('#edit-key', '~^zz(\\d+)$')
  await page.fill('#edit-source', 'rtsp://127.0.0.1:9/zone$G1')
  await page.check('#edit-demand')
  await page.click('form.stack button[type=submit]')
  await page.waitForFunction(() => [...document.querySelectorAll('section table tbody tr td:nth-child(2) code')].some(c => c.textContent === '~^zz(\\d+)$'))
  check('the added pattern is in the table', true)
  await page.fill('#test-name', 'zz5')
  await page.keyboard.press('Enter')
  await page.waitForFunction(() => document.body.innerText.includes('rtsp://127.0.0.1:9/zone5'))
  check('a name it covers is expanded into its source', true)
  await shot('3-added')

  // Edit it: a list in place of the one source, one source again, then none.
  const row = () => page.locator('section table tbody tr').filter({ has: page.locator('td:nth-child(2) code', { hasText: '~^zz(\\d+)$' }) }).first()
  const saveEdit = async (source, sources, demand) => {
    await page.getByRole('button', { name: 'Edit ~^zz(\\d+)$', exact: true }).click()
    await page.fill('#edit-source', source)
    await page.fill('#edit-sources', sources)
    await page.setChecked('#edit-demand', demand)
    await page.click('form.stack button[type=submit]')
    await page.waitForFunction(() => { const f = document.querySelector('form.stack'); return f.hidden || /Not saved/.test(f.innerText) })
    const said = (await page.locator('form.stack').isHidden()) ? '' : await page.locator('form.stack').innerText()
    if (said) await page.getByRole('button', { name: 'Cancel', exact: true }).click()
    await sleep(300)
    return { said: said.split('Not saved:')[1] ?? '', shown: await row().innerText() }
  }
  let edited = await saveEdit('', 'rtsp://127.0.0.1:9/a$G1\nrtsp://127.0.0.1:9/b$G1', true)
  check('an entry with one source takes a list', !edited.said && edited.shown.includes('/a$G1') && edited.shown.includes('/b$G1') && !edited.shown.includes('/zone'), edited.said)
  edited = await saveEdit('rtsp://127.0.0.1:9/c$G1', '', true)
  check('a list is replaced by one source', !edited.said && edited.shown.includes('/c$G1') && !edited.shown.includes('/a$G1'), edited.said)
  edited = await saveEdit('', '', false)
  check('an emptied source leaves a publisher path', !edited.said && edited.shown.includes('waits for a publisher'), edited.said)
  await page.getByRole('button', { name: 'Delete ~^zz(\\d+)$', exact: true }).click()
  await page.click('dialog button.danger')
  await page.waitForFunction(() => ![...document.querySelectorAll('section table tbody tr td:nth-child(2) code')].some(c => c.textContent === '~^zz(\\d+)$'))
  check('the deleted entry leaves the table', true)

  // A phone's width, dark mode.
  await page.setViewportSize({ width: 390, height: 800 })
  await page.emulateMedia({ colorScheme: 'dark' })
  await sleep(300)
  await shot('4-phone-dark')
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth + 1)
  check('no horizontal overflow at 390 px', !overflow)

  check('no console error', errors.length === 0, errors.join(' | '))
  check('no request to another origin', foreign.length === 0, foreign.join(' | '))
} finally {
  await browser.close()
  server.child.kill()
}

// The page is a 404 when the web interface is off.
const off = await start(false)
try {
  const r = await fetch(off.base + '/paths.html', { headers: { Authorization: 'Bearer ' + TOKEN } })
  check('the page is 404 when api.web_ui is false', r.status === 404, 'status ' + r.status)
} finally {
  off.child.kill()
}
const failed = checks.filter(c => !c.ok).length
console.log(`${checks.length - failed}/${checks.length} checks passed`)
process.exit(failed ? 1 : 0)

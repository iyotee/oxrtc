// The web login of several principals in a real browser (F20H3): headless Edge
// through Playwright against the real API router and web interface behind a
// real `oxrtc-auth` engine (the `auth_users_stand_in` example). A viewer of one
// stream, an operator of `cam*` and an administrator log in with their own
// credential; what each sees and may do is read from the page and the API.
//
//   node scripts/auth_login_proof.mjs <stand-in exe> <playwright dir> <out dir>
//
// The playwright dir is a `node_modules/playwright` (openIVR's frontend has one).
import { spawn } from 'node:child_process'
import fs from 'node:fs'
import { createRequire } from 'node:module'

const [exe, playwrightDir, out] = process.argv.slice(2)
if (!exe || !playwrightDir || !out) throw new Error('usage: auth_login_proof.mjs <exe> <playwright dir> <out dir>')
const { chromium } = createRequire(import.meta.url)(playwrightDir)
fs.mkdirSync(out, { recursive: true })
let failed = 0
const check = (name, ok, detail = '') => { if (!ok) failed++; console.log((ok ? 'PASS ' : 'FAIL ') + name + (detail ? ' - ' + detail : '')) }

const server = spawn(exe, [], { stdio: ['pipe', 'pipe', 'inherit'] })
const base = await new Promise((resolve, reject) => {
  let text = ''
  server.stdout.on('data', c => { text += c; const m = /listening (\S+)/.exec(text); if (m) resolve('http://' + m[1]) })
  server.on('exit', code => reject(new Error('stand-in exited ' + code)))
  setTimeout(() => reject(new Error('stand-in did not start')), 60000)
})

const browser = await chromium.launch({ channel: 'msedge', headless: true })
const errors = []
let expecting = false // a refusal this script asks for logs its own console line
const fresh = async () => {
  const page = await (await browser.newContext({ viewport: { width: 1100, height: 800 } })).newPage()
  page.on('console', m => { if (m.type() === 'error' && !expecting) errors.push(m.text()) })
  page.on('pageerror', e => errors.push(String(e)))
  return page
}
const status = async (page, method, url) => { expecting = true; try { return await page.evaluate(async ([m, u]) => (await fetch(u, { method: m, credentials: 'same-origin' })).status, [method, url]) } finally { await new Promise(r => setTimeout(r, 100)); expecting = false } }
const listed = async page => { await page.waitForSelector('#streams tr, #empty:not([hidden])'); return (await page.locator('#streams tr td:nth-child(2)').allInnerTexts()).map(t => t.trim()).sort() }
const signIn = async (page, user, pass, to = '/index.html') => {
  // Where Basic is offered the browser's own prompt comes first and a cancelled
  // one lands on the login page (headless Edge cannot show that page): go there.
  await page.goto(base + '/login.html?next=' + encodeURIComponent(to.slice(1)))
  await page.fill('#username', user)
  await page.fill('#password', pass)
  await page.click('#submit')
  await page.waitForURL(url => url.pathname.endsWith(to))
}

try {
  // The viewer of cam1.
  const viewer = await fresh()
  await signIn(viewer, 'viewer', 'viewpw')
  const names = await listed(viewer)
  check('the viewer logs in and the list shows cam1 only', names.length === 1 && names[0].includes('cam1'), JSON.stringify(names))
  await viewer.screenshot({ path: `${out}/1-viewer-list.png` })
  check('another stream read is 403', (await status(viewer, 'GET', 'api/streams?src=cam2')) === 403)
  check('its own stream read is 200', (await status(viewer, 'GET', 'api/streams?src=cam1')) === 200)
  check('the add form is refused (403)', (await status(viewer, 'PUT', 'api/streams?name=mine&src=publisher:')) === 403)
  check('the log and the configuration are refused (403)', (await status(viewer, 'GET', 'api/log')) === 403 && (await status(viewer, 'GET', 'api/config')) === 403)
  const whoami = await viewer.evaluate(async () => (await fetch('api/auth/whoami', { credentials: 'same-origin' })).json())
  check('whoami says viewer, read, session', whoami.user === 'viewer' && whoami.actions.join() === 'read' && whoami.session === true, JSON.stringify(whoami))
  expecting = true // its file finder asks an api-only route and is refused
  await viewer.goto(base + '/add.html')
  check('the add page opens for it (any grant reads a page)', (await viewer.locator('h1').innerText()).length > 0)
  await viewer.waitForLoadState('networkidle')
  expecting = false
  await viewer.screenshot({ path: `${out}/2-viewer-add.png` })
  // Log out: the session is gone.
  await viewer.evaluate(() => fetch('api/logout', { method: 'POST', credentials: 'same-origin' }))
  const after = await viewer.evaluate(async () => (await fetch('api/login', { credentials: 'same-origin' })).json())
  check('log out ends the session', after.session === false)

  // The operator of cam*.
  const operator = await fresh()
  await signIn(operator, 'operator', 'operatorpw')
  const seen = await listed(operator)
  check('the operator sees cam1 and cam2, not lobby', seen.length === 2 && seen.every(n => n.includes('cam')), JSON.stringify(seen))
  const added = await status(operator, 'PUT', 'api/streams?name=cam5&src=publisher:')
  check('the operator adds cam5 (past the gate)', added !== 403 && added !== 401, 'status ' + added)
  check('and not lobby2', (await status(operator, 'PUT', 'api/streams?name=lobby2&src=publisher:')) === 403)
  await operator.screenshot({ path: `${out}/3-operator-list.png` })

  // The administrator.
  const admin = await fresh()
  await signIn(admin, 'admin', 'adminpw')
  const all = await listed(admin)
  check('the administrator sees every stream', all.length >= 4 && all.some(n => n.includes('lobby')) && all.some(n => n.includes('cam5')), JSON.stringify(all))
  check('and the log is past the gate', (await status(admin, 'GET', 'api/log')) !== 403)
  await admin.screenshot({ path: `${out}/4-admin-list.png` })

  // A wrong password: the same words for a wrong one and an unknown name, then the limit.
  const guesser = await fresh()
  expecting = true
  await guesser.goto(base + '/login.html')
  const tries = await guesser.evaluate(async () => {
    const post = async (username, password) => (await fetch('api/login', { method: 'POST', credentials: 'same-origin', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ username, password }) })).status
    const out = []
    out.push(await post('viewer', 'nope'), await post('ghost', 'nope'), await post('nothing', 'wrong'), await post('viewer', ''), await post('', ''))
    out.push(await post('viewer', 'viewpw'))
    return out
  })
  check('wrong password, unknown name, wrong again: 401 five times', tries.slice(0, 5).every(s => 401 === s), tries.join())
  check('the sixth login, the right one, is 429 (the limit)', tries[5] === 429, tries.join())
  // The login page's own words for it.
  await guesser.goto(base + '/login.html')
  await guesser.fill('#username', 'viewer')
  await guesser.fill('#password', 'viewpw')
  await guesser.click('#submit')
  await guesser.waitForSelector('#error:not([hidden])')
  const words = await guesser.locator('#error').innerText()
  check('the page says so', /Too many failed logins/.test(words), words)
  await guesser.screenshot({ path: `${out}/5-limited.png` })
  expecting = false
} finally {
  check('no console error', errors.length === 0, errors.slice(0, 3).join(' | '))
  await browser.close()
  server.stdin.end()
}
console.log(failed === 0 ? 'ALL PASS' : failed + ' FAILED')
process.exit(failed === 0 ? 0 : 1)

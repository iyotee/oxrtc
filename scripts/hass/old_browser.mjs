// Home Assistant's own frontend in headless Edge, on the live camera card (HASSHM3).
//   node old_browser.mjs <ha url> <password> <seconds> <out.json> [<screenshot.png>]
// Logs in through the login form, opens the dashboard that holds a live picture-entity card and measures what the card plays:
// the page's own RTCPeerConnection is read through getStats (resolution, frames decoded a second, packets lost) and the time
// from the dashboard's navigation to the first decoded picture. No credential is printed or written.
import { createRequire } from 'node:module'
import fs from 'node:fs'

const require = createRequire('K:/LABS/CascadeProjects/openIVR/frontend/node_modules/')
const { chromium } = require('playwright')
const [, , haUrl, password, secondsArg, outFile, shot] = process.argv
const seconds = Number(secondsArg || 8)

const browser = await chromium.launch({ channel: 'msedge', headless: true, args: ['--no-sandbox'] })
const page = await browser.newPage({ viewport: { width: 1280, height: 900 } })
await page.addInitScript(() => {
  const Native = window.RTCPeerConnection
  window.__pcs = []
  window.__offers = []
  window.RTCPeerConnection = function (...args) {
    const pc = new Native(...args)
    window.__pcs.push(pc)
    return pc
  }
  window.RTCPeerConnection.prototype = Native.prototype
})
const result = { ha: 'headless Edge', login: false }
try {
  await page.goto(haUrl + '/', { waitUntil: 'domcontentloaded' })
  await page.waitForSelector('input[name=username]', { timeout: 60000 })
  await page.fill('input[name=username]', 'rig')
  await page.fill('input[name=password]', password)
  await page.keyboard.press('Enter')
  await page.waitForSelector('home-assistant', { timeout: 60000 })
  await page.waitForFunction(() => location.pathname.startsWith('/lovelace') || location.pathname === '/', { timeout: 60000 })
  result.login = true
  const started = Date.now()
  await page.goto(haUrl + '/lovelace/cam', { waitUntil: 'domcontentloaded' })
  const first = await page
    .waitForFunction(() => {
      const find = (root) => {
        for (const el of root.querySelectorAll('*')) {
          if (el.tagName === 'VIDEO' && el.videoWidth > 0 && el.currentTime > 0) return el
          if (el.shadowRoot) {
            const hit = find(el.shadowRoot)
            if (hit) return hit
          }
        }
        return null
      }
      return find(document) ? true : null
    }, null, { timeout: 45000, polling: 100 })
    .then(() => Date.now() - started)
    .catch(() => null)
  result.first_picture_ms = first
  await page.waitForTimeout(seconds * 1000)
  Object.assign(result, await page.evaluate(async () => {
    const find = (root, tag) => {
      for (const el of root.querySelectorAll('*')) {
        if (el.tagName === tag) return el
        if (el.shadowRoot) {
          const hit = find(el.shadowRoot, tag)
          if (hit) return hit
        }
      }
      return null
    }
    const video = find(document, 'VIDEO')
    const out = { pcs: window.__pcs.length, video_element: video ? { w: video.videoWidth, h: video.videoHeight, t: video.currentTime } : null }
    const pc = window.__pcs[window.__pcs.length - 1]
    if (pc) {
      out.connection = pc.connectionState
      const stats = await pc.getStats()
      stats.forEach((s) => {
        if (s.type === 'inbound-rtp' && s.kind === 'video') {
          out.video = { framesDecoded: s.framesDecoded, width: s.frameWidth, height: s.frameHeight, fps: s.framesPerSecond, lost: s.packetsLost }
        }
      })
    }
    return out
  }))
  if (shot) await page.screenshot({ path: shot })
} catch (error) {
  result.error = String(error).split('\n')[0]
  if (shot) await page.screenshot({ path: shot }).catch(() => {})
}
fs.writeFileSync(outFile, JSON.stringify(result, null, 1))
console.log(JSON.stringify(result))
await browser.close()

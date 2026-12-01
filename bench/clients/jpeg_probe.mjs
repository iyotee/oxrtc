// Snapshot and Motion JPEG probe: frame.jpeg fetched from a page, the picture's code read off it, and an
// <img src=stream.mjpeg> shown for a while, in headless Edge (or Firefox).
//
// Usage: node jpeg_probe.mjs <job.json> <out.json>
//
// job.json: { channel, spec: { upstream, auth, e0, frame_ms, width },
//             snapshots?: [ { name, path, count, gap_ms, spread_ms } ],
//             img?: { name, path, seconds, warmup_ms } }
// out.json: { ua, snapshots: { name: [ { status, bytes, time_ms, headers_ms, code, age_ms, w, started_ms } ] },
//             img: { name: { first_picture_ms, latency_ms {mean,p50,p95,min,n}, frames } }, error? }
//
// A snapshot: the time from the request to the whole body, and the picture's age when it arrived -
// the wall clock minus the emission time of the frame code read off the picture (E0 + n x frame).
// Same origin as the server under test (page_server.mjs).
import { createRequire } from 'node:module'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { serve } from './page_server.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const from = process.env.OXRTC_PLAYWRIGHT_FROM || join(here, '..', '..', '..', 'openIVR', 'frontend', 'package.json')
const pw = createRequire(from)('playwright')
const [jobPath, outPath] = process.argv.slice(2)
const job = JSON.parse(readFileSync(jobPath, 'utf8'))
const lib = { '/__framecode.js': join(here, 'framecode.js') }

const PAGE = '<!doctype html><html><body style="margin:0"><img id=i><script src="/__framecode.js"></script><script>' +
  'window.snap=async(url,ref)=>{const t0=Date.now();const r=await fetch(url,{cache:"no-store"});const t1=Date.now();const blob=await r.blob();const t2=Date.now();' +
  'let code=-1,w=0;try{const bmp=await createImageBitmap(blob);w=bmp.width;const b=benchFrameCode.bandSize(bmp.width,ref);const c=document.createElement("canvas");c.width=b.width;c.height=b.height;' +
  'const x=c.getContext("2d",{willReadFrequently:true});x.drawImage(bmp,0,0,b.width,b.height,0,0,b.width,b.height);code=benchFrameCode.decodeRgba(x.getImageData(0,0,b.width,b.height).data,b.width,bmp.width,ref)}catch(e){}' +
  'return{status:r.status,bytes:blob.size,time_ms:t2-t0,headers_ms:t1-t0,code,w,started_ms:t0,done_ms:t2}};' +
  'window.showImg=(url)=>{window.t0=Date.now();document.getElementById("i").src=url};' +
  'window.sampleImg=(ref)=>{const i=document.getElementById("i");if(!i.naturalWidth)return{code:-1,now:Date.now()};const b=benchFrameCode.bandSize(i.naturalWidth,ref);const c=window.__c||(window.__c=document.createElement("canvas"));c.width=b.width;c.height=b.height;' +
  'const x=c.getContext("2d",{willReadFrequently:true});x.drawImage(i,0,0,b.width,b.height,0,0,b.width,b.height);return{code:benchFrameCode.decodeRgba(x.getImageData(0,0,b.width,b.height).data,b.width,i.naturalWidth,ref),now:Date.now()}};' +
  '</script></body></html>'

const GOLDEN = 0.6180339887498949
const spec = job.spec
const period = 4096 * spec.frame_ms
const wrap = d => { let x = ((d % period) + period) % period; if (x > period / 2) x -= period; return x }
const pct = (a, q) => a.length ? Math.round(a[Math.min(a.length - 1, Math.floor(q * (a.length - 1)))]) : null
const result = { snapshots: {}, img: {} }
let browser, server
try {
  const type = job.channel === 'firefox' ? pw.firefox : pw.chromium
  browser = await type.launch(job.channel === 'firefox' ? { headless: true } : { channel: job.channel || 'msedge', headless: true })
  server = await serve(spec, { lib, pages: { '/__probe__.html': PAGE } })
  const origin = 'http://127.0.0.1:' + server.address().port
  const ctx = await browser.newContext()
  const tab = await ctx.newPage()
  await tab.goto(origin + '/__probe__.html')
  result.ua = await tab.evaluate(() => navigator.userAgent)
  for (const s of job.snapshots || []) {
    const got = []
    for (let i = 0; i < s.count; i++) {
      await tab.waitForTimeout((s.gap_ms || 0) + Math.floor(((i * GOLDEN) % 1) * (s.spread_ms || 0)))
      const r = await tab.evaluate(([u, w]) => window.snap(u, w).catch(e => ({ status: 0, error: String(e) })), [origin + s.path, spec.width])
      r.age_ms = r.code >= 0 && spec.e0 != null ? Math.round(wrap(r.done_ms - (spec.e0 + r.code * spec.frame_ms))) : null
      got.push(r)
    }
    result.snapshots[s.name] = got
  }
  if (job.img) {
    const im = job.img
    await tab.evaluate(u => window.showImg(u), origin + im.path)
    const started = Date.now()
    const samples = []
    while (Date.now() - started < im.seconds * 1000) {
      await tab.waitForTimeout(100)
      samples.push(await tab.evaluate(w => window.sampleImg(w), spec.width))
    }
    const first = samples.find(s => s.code >= 0)
    const late = samples.filter(s => s.now - started > (im.warmup_ms ?? 4000) && s.code >= 0)
    const lat = spec.e0 == null ? [] : late.map(s => wrap(s.now - (spec.e0 + s.code * spec.frame_ms))).sort((a, b) => a - b)
    result.img[im.name] = {
      first_picture_ms: first ? first.now - started : null,
      latency_ms: { mean: lat.length ? Math.round(lat.reduce((a, b) => a + b, 0) / lat.length) : null, p50: pct(lat, 0.5), p95: pct(lat, 0.95), min: pct(lat, 0), n: lat.length },
      codes_changing: new Set(late.map(s => s.code)).size, started_ms: started, ended_ms: Date.now(),
    }
  }
  await ctx.close()
} catch (e) {
  result.error = String(e).slice(0, 500)
} finally {
  if (server) server.close()
  if (browser) await browser.close().catch(() => {})
}
writeFileSync(outPath, JSON.stringify(result))
process.exit(0)

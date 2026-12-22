// go2rtc's WebSocket consumers for an audio-only stream (AUD1): what it answers to the `mse` and `mp4` messages
// of its own web page, and how many media bytes follow.
//
// Usage: node mse_probe.mjs <ws url> <out.json> [codecs]
// `codecs` is the list the browser would send ('avc1.640029,mp4a.40.2,flac,opus' by default: what go2rtc's player
// sends from a browser that plays all of them).
import { writeFileSync } from 'node:fs'

const [url, outPath, codecs] = process.argv.slice(2)
const out = { url, messages: [], binaryBytes: 0, binaryMessages: 0, error: null }
const ws = new WebSocket(url)
ws.binaryType = 'arraybuffer'
const done = () => {
  writeFileSync(outPath, JSON.stringify(out))
  process.exit(0)
}
const timer = setTimeout(() => {
  out.error = out.error || 'timeout'
  done()
}, 6000)
ws.onopen = () => {
  ws.send(JSON.stringify({ type: 'mse', value: codecs || 'avc1.640029,mp4a.40.2,flac,opus' }))
}
ws.onmessage = ev => {
  if (typeof ev.data === 'string') {
    if (out.messages.length < 10) out.messages.push(ev.data.slice(0, 300))
  } else {
    out.binaryMessages++
    out.binaryBytes += ev.data.byteLength
    if (out.binaryMessages === 1) out.firstBinary = Buffer.from(ev.data).subarray(0, 64).toString('hex')
    if (out.binaryBytes > 200000) {
      clearTimeout(timer)
      done()
    }
  }
}
ws.onclose = () => {
  clearTimeout(timer)
  done()
}
ws.onerror = () => {
  out.error = 'websocket error'
}
setTimeout(done, 4500)

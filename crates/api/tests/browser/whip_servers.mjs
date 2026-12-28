// The reference servers the publisher proofs run against, started on free
// loopback ports from scratch configurations (never the owner's NVR's ports):
// go2rtc 1.9.15 (`POST /api/webrtc?dst=`, a stream made by an empty `streams:`
// entry) and MediaMTX 1.21.3 (`POST /<path>/whip`). Each server object says
// where its WHIP endpoint is, which page of its own origin a script may be
// injected into, and how many bytes it has received on the path.
import { spawn } from 'node:child_process'
import { mkdtempSync, writeFileSync } from 'node:fs'
import net from 'node:net'
import dgram from 'node:dgram'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

/** A port free for TCP and for UDP on every interface (a listener that binds both). */
export async function freePort() {
  let last = null
  for (let attempt = 0; attempt < 400; attempt++) {
    const port = await new Promise((resolve, reject) => {
      const server = net.createServer()
      server.once('error', reject)
      server.listen(0, '127.0.0.1', () => {
        const { port } = server.address()
        server.close(() => resolve(port))
      })
    })
    const udp = await new Promise((resolve) => {
      const socket = dgram.createSocket('udp4')
      socket.once('error', (error) => {
        last = error
        resolve(false)
      })
      socket.bind(port, () => socket.close(() => resolve(true)))
    })
    if (udp) return port
  }
  throw new Error('no free port' + (last ? ': ' + last.message : ''))
}

async function until(what, probe, ms = Number(process.env.OXRTC_READY_MS) || 60000) {
  const end = Date.now() + ms
  while (Date.now() < end) {
    try {
      if (await probe()) return
    } catch (_) {
      /* not yet */
    }
    await sleep(150)
  }
  throw new Error(`${what}: not ready in ${ms / 1000} s`)
}

/** A listing read, once more when the server (busy answering a session's exchange) is slow to answer. */
const getJson = async (url) => {
  for (let attempt = 0; ; attempt++) {
    try {
      return await (await fetch(url, { signal: AbortSignal.timeout(10000) })).json()
    } catch (error) {
      if (attempt >= 2) throw error
    }
  }
}

class Server {
  constructor(name, exe) {
    this.name = name
    this.exe = exe
    this.dir = mkdtempSync(join(tmpdir(), `whip-${name}-`))
    this.child = null
    this.log = ''
  }

  spawn(args) {
    this.child = spawn(this.exe, args, { cwd: this.dir, stdio: ['ignore', 'pipe', 'pipe'] })
    const keep = (chunk) => {
      this.log = (this.log + chunk).slice(-20000)
    }
    this.child.stdout.on('data', keep)
    this.child.stderr.on('data', keep)
  }

  /** Stops the server this object started (its own process, by its id). */
  async stop() {
    if (!this.child) return
    const child = this.child
    this.child = null
    const gone = new Promise((resolve) => child.once('exit', resolve))
    child.kill()
    await Promise.race([gone, sleep(5000)])
  }
}

export class Go2rtc extends Server {
  constructor(exe) {
    super('go2rtc', exe)
  }

  async start() {
    this.api = await freePort()
    this.webrtc = await freePort()
    this.rtsp = await freePort()
    writeFileSync(
      join(this.dir, 'go2rtc.yaml'),
      `api:\n  listen: "127.0.0.1:${this.api}"\nrtsp:\n  listen: "127.0.0.1:${this.rtsp}"\nwebrtc:\n  listen: ":${this.webrtc}"\nstreams:\n  cam:\nlog:\n  level: info\n`,
    )
    this.spawn(['-config', join(this.dir, 'go2rtc.yaml')])
    this.base = `http://127.0.0.1:${this.api}`
    await until('go2rtc', async () => (await fetch(this.base + '/api')).ok)
    this.endpoint = '/api/webrtc?dst=cam'
    this.page = this.base + '/'
  }

  /** `{ bytes, producers }` on the stream `cam`. */
  async listing() {
    const cam = (await getJson(this.base + '/api/streams')).cam || {}
    const producers = cam.producers || []
    let bytes = 0
    for (const p of producers) {
      bytes += p.bytes_recv || 0
      for (const r of p.receivers || []) bytes += r.bytes || 0
    }
    return { bytes, producers: producers.length, raw: producers }
  }
}

export class Mediamtx extends Server {
  constructor(exe) {
    super('mediamtx', exe)
  }

  async start() {
    this.http = await freePort()
    this.udp = await freePort()
    this.apiPort = await freePort()
    const off = ['rtsp', 'rtmp', 'hls', 'srt', 'moq', 'metrics', 'pprof', 'playback'].map((k) => `${k}: no`).join('\n')
    writeFileSync(
      join(this.dir, 'mediamtx.yml'),
      `logLevel: info\n${off}\napi: yes\napiAddress: 127.0.0.1:${this.apiPort}\nwebrtc: yes\nwebrtcAddress: 127.0.0.1:${this.http}\n` +
        `webrtcLocalUDPAddress: :${this.udp}\nwebrtcLocalTCPAddress: ''\nwebrtcAllowOrigins: ['*']\nwebrtcAdditionalHosts: ['127.0.0.1']\npaths:\n  cam: {}\n`,
    )
    this.spawn([join(this.dir, 'mediamtx.yml')])
    this.base = `http://127.0.0.1:${this.http}`
    await until('mediamtx', async () => (await getJson(`http://127.0.0.1:${this.apiPort}/v3/paths/list`)).itemCount >= 0)
    this.endpoint = '/cam/whip'
    this.page = this.base + '/cam/'
  }

  async listing() {
    const path = await getJson(`http://127.0.0.1:${this.apiPort}/v3/paths/get/cam`)
    return { bytes: path.inboundBytes || 0, producers: path.ready ? 1 : 0, raw: path }
  }
}

/** Starts the reference `name` ('go2rtc' or 'mediamtx') from the binary `exe`. */
export async function startReference(name, exe) {
  const server = name === 'go2rtc' ? new Go2rtc(exe) : name === 'mediamtx' ? new Mediamtx(exe) : null
  if (!server) throw new Error(`unknown reference ${name}`)
  try {
    await server.start()
  } catch (error) {
    await server.stop()
    throw new Error(`${error.message}\n--- ${name}'s own output ---\n${server.log}`)
  }
  return server
}

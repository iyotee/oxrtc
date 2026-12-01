// The page server of the bench's browser probes: a page, the player libraries and a proxy to the
// server under test, on one origin on a free port of 127.0.0.1.
//
// Every request of a probed page goes through it: "/api/..." (and any path of the server's own that
// is not a file this server holds) is passed on to spec.upstream unchanged, with spec.auth added as
// the Authorization header (as Home Assistant's ingress adds the API's credential), WebSocket
// upgrades piped raw. Same origin means a canvas may read a video or an image (no CORS) and every
// contender is reached the same way. A browser keeps six connections an origin: each probed reader
// that must be able to hold a stream of its own is given a server of its own.
import { existsSync, readFileSync } from 'node:fs'
import http from 'node:http'
import net from 'node:net'
import { join } from 'node:path'

// ctx: { pages: { '/x.html': html }, lib: { '/x.js': file }, www?: a folder served for spec.kind "player" }
export function serve(spec, ctx) {
  const up = new URL(spec.upstream)
  const s = http.createServer((req, res) => {
    const path = req.url.split('?')[0]
    if (ctx.pages && ctx.pages[path]) { res.writeHead(200, { 'content-type': 'text/html' }); return res.end(ctx.pages[path]) }
    if (ctx.lib && ctx.lib[path]) { res.writeHead(200, { 'content-type': 'text/javascript' }); return res.end(readFileSync(ctx.lib[path])) }
    if (ctx.www && !path.startsWith('/api/')) {
      const file = join(ctx.www, path)
      if (file.startsWith(ctx.www) && existsSync(file) && !file.endsWith('/')) {
        try {
          const body = readFileSync(file)
          res.writeHead(200, { 'content-type': file.endsWith('.js') ? 'text/javascript' : 'text/html' })
          return res.end(body)
        } catch { /* fall through */ }
      }
      res.writeHead(404); return res.end()
    }
    const headers = { ...req.headers }
    if (spec.auth) headers.authorization = spec.auth
    const r = http.request({ host: up.hostname, port: up.port, path: req.url, method: req.method, headers },
      ur => { res.writeHead(ur.statusCode, ur.headers); ur.pipe(res) })
    r.on('error', () => res.destroy())
    res.on('close', () => r.destroy())
    req.pipe(r)
  })
  s.on('upgrade', (req, socket, head) => {
    const u = net.connect(up.port, up.hostname, () => {
      const h = { ...req.headers }
      if (spec.auth) h.authorization = spec.auth
      u.write(req.method + ' ' + req.url + ' HTTP/1.1\r\n' + Object.entries(h).map(([k, v]) => k + ': ' + v + '\r\n').join('') + '\r\n')
      if (head && head.length) u.write(head)
      u.pipe(socket); socket.pipe(u)
    })
    u.on('error', () => socket.destroy())
    socket.on('error', () => u.destroy())
  })
  return new Promise(r => s.listen(0, '127.0.0.1', () => r(s)))
}

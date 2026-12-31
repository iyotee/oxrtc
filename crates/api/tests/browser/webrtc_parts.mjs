// The pure half of webrtc.html (webrtc_parts.js) read the way go2rtc's page reads
// the `media` query, with no browser: `node webrtc_parts.mjs` exits 0 when every
// case holds. The page itself is proven in a browser by webrtc_page.mjs.
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import vm from 'node:vm'
import assert from 'node:assert/strict'

const here = dirname(fileURLToPath(import.meta.url))
const window = { URL }
vm.runInNewContext(readFileSync(join(here, '..', '..', 'src', 'web', 'webrtc_parts.js'), 'utf8'), { window, URL })
const M = window.OXMagic

// go2rtc's rule for each word of `media`.
const viewer = M.plan(null)
assert.equal(viewer.media, 'video+audio')
assert.deepEqual([...viewer.receive], ['video', 'audio'])
assert.equal(viewer.user, null)
assert.equal(viewer.display, null)
assert.equal(M.captures(viewer), false)

const cam = M.plan('camera+microphone')
assert.deepEqual({ ...cam.user }, { video: true, audio: true })
assert.deepEqual([...cam.receive], [])
assert.equal(M.captures(cam), true)

assert.deepEqual({ ...M.plan('camera').user }, { video: true, audio: false })
assert.deepEqual({ ...M.plan('microphone').user }, { video: false, audio: true })
assert.deepEqual({ ...M.plan('display').display }, { video: true, audio: false })
assert.deepEqual({ ...M.plan('display+speaker').display }, { video: true, audio: true })
assert.deepEqual([...M.plan('video').receive], ['video'])
assert.deepEqual([...M.plan('audio').receive], ['audio'])

// Two-way audio: the microphone is sent beside the received picture (go2rtc's page).
const talk = M.plan('video+audio+microphone')
assert.equal(talk.talk, true)
assert.deepEqual([...talk.receive], ['video', 'audio'])
assert.deepEqual({ ...talk.user }, { video: false, audio: true })
assert.equal(M.plan('camera+microphone').talk, false)

// A value that names nothing asks for nothing (the page says so).
const nothing = M.plan('nothing')
assert.equal(nothing.user, null)
assert.equal(nothing.display, null)
assert.deepEqual([...nothing.receive], [])
assert.equal(M.plan('').media, 'video+audio')

// links.html: `src` when the value names video (or is `audio`), else `dst`.
assert.equal(M.pageLink('cam', 'video+audio'), 'webrtc.html?src=cam&media=video+audio')
assert.equal(M.pageLink('cam', 'video+audio+microphone'), 'webrtc.html?src=cam&media=video+audio+microphone')
assert.equal(M.pageLink('cam', 'camera+microphone'), 'webrtc.html?dst=cam&media=camera+microphone')
assert.equal(M.pageLink('cam', 'display+speaker'), 'webrtc.html?dst=cam&media=display+speaker')
assert.equal(M.pageLink('cam', 'audio'), 'webrtc.html?src=cam&media=audio')

// The socket is the page's own origin with its own query, as go2rtc forwards it.
assert.equal(M.socketUrl('http://h:1984/webrtc.html?dst=cam&media=camera+microphone', '?dst=cam&media=camera+microphone'), 'ws://h:1984/api/ws?dst=cam&media=camera+microphone')
assert.equal(M.socketUrl('https://h/x/webrtc.html', '?src=a'), 'wss://h/x/api/ws?src=a')

// The role: src wins when both are given, as the server's socket does.
assert.deepEqual({ ...M.role(new URLSearchParams('src=a&dst=b')) }, { part: 'src', stream: 'a' })
assert.deepEqual({ ...M.role(new URLSearchParams('dst=b')) }, { part: 'dst', stream: 'b' })
assert.equal(M.role(new URLSearchParams('media=camera')), null)

// Plain words for a failed capture.
assert.match(M.captureError({ name: 'NotAllowedError' }, 'camera'), /did not allow the camera/)
assert.match(M.captureError({ name: 'NotFoundError' }, 'microphone'), /no microphone/)
assert.match(M.captureError({ name: 'NotReadableError' }, 'camera'), /busy/)
assert.match(M.captureError({ name: 'Other', message: 'boom' }, 'screen'), /boom/)
console.log('webrtc_parts: all cases hold')

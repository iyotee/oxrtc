// The pure half of the publish page (whip_parts.js) with no browser:
// `node whip_parts.mjs` exits 0 when every case and every generated offer holds.
// `reorderOffer` is the page's fallback for a browser whose transceivers have no
// `setCodecPreferences`; it reads the browser's own offer, so it is checked on
// offers of the shape Chromium, Firefox and Safari write and on 20000 random
// ones (a seeded generator: the same run every time) that must never throw.
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import vm from 'node:vm'
import assert from 'node:assert/strict'

const here = dirname(fileURLToPath(import.meta.url))
const window = {}
vm.runInNewContext(readFileSync(join(here, '..', '..', 'src', 'web', 'whip_parts.js'), 'utf8'), { window })
const { reorderOffer } = window.OXWhip

const media = (kind, types) => `m=${kind} 9 UDP/TLS/RTP/SAVPF ${types.join(' ')}`
const offer = (...sections) => ['v=0', 'o=- 1 2 IN IP4 127.0.0.1', 's=-', 't=0 0', ...sections.flat(), ''].join('\r\n')

// An offer as Chromium writes it: VP8 first, H.264 two profiles, retransmission after each.
const video = [
  media('video', [96, 97, 98, 99, 100, 101, 102, 103]),
  'a=mid:0', 'a=sendonly',
  'a=rtpmap:96 VP8/90000', 'a=rtcp-fb:96 nack',
  'a=rtpmap:97 rtx/90000', 'a=fmtp:97 apt=96',
  'a=rtpmap:98 H264/90000', 'a=fmtp:98 level-asymmetry-allowed=1;packetization-mode=0;profile-level-id=42e01f',
  'a=rtpmap:99 rtx/90000', 'a=fmtp:99 apt=98',
  'a=rtpmap:100 H264/90000', 'a=fmtp:100 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f',
  'a=rtpmap:101 rtx/90000', 'a=fmtp:101 apt=100',
  'a=rtpmap:102 VP9/90000', 'a=rtpmap:103 rtx/90000', 'a=fmtp:103 apt=102',
  'a=rtcp-fb:* goog-remb',
]
const audio = [media('audio', [111, 0, 8, 63]), 'a=mid:1', 'a=rtpmap:111 opus/48000/2', 'a=rtpmap:63 red/48000/2', 'a=fmtp:63 111/111']

const typesOf = (sdp, kind) => (new RegExp(`^m=${kind} \\d+ \\S+ ([\\d ]+)$`, 'm').exec(sdp) || [0, ''])[1].split(' ').filter(Boolean)

// Automatic: H.264 first (packetization mode 1 before mode 0), then VP9, then VP8, each with its rtx.
const auto = reorderOffer(offer(video, audio), 'video', null)
assert.deepEqual(typesOf(auto, 'video'), ['100', '101', '98', '99', '102', '103', '96', '97'])
assert.ok(auto.includes('a=rtpmap:96 VP8/90000') && auto.includes('a=rtcp-fb:* goog-remb'), 'no line is lost')
assert.equal(auto.split('\r\n').filter((l) => l.startsWith('m=audio')).length, 1)
assert.equal(auto.replace(/m=video.*\r\n/, ''), offer(video, audio).replace(/m=video.*\r\n/, '').split('\r\n').filter(() => true).join('\r\n'), 'only the video m-line moved')

// Pinned: VP9 and its rtx stay, every other video codec and its lines go.
const vp9 = reorderOffer(offer(video, audio), 'video', 'video/VP9')
assert.deepEqual(typesOf(vp9, 'video'), ['102', '103'])
assert.ok(!/a=(rtpmap|fmtp|rtcp-fb):(96|97|98|99|100|101)\s/.test(vp9))
assert.deepEqual(typesOf(vp9, 'audio'), ['111', '0', '8', '63'], 'the other kind is untouched')
// A codec the offer lacks: the offer comes back as it was (the page then says so).
assert.equal(reorderOffer(offer(video, audio), 'video', 'video/AV1'), offer(video, audio))
// Audio: Opus first, G.711 after, redundancy last; pinned drops redundancy.
assert.deepEqual(typesOf(reorderOffer(offer(video, audio), 'audio', null), 'audio'), ['111', '8', '0', '63'])
assert.deepEqual(typesOf(reorderOffer(offer(video, audio), 'audio', 'audio/PCMA'), 'audio'), ['8'])
// Idempotent, LF endings kept, and the limits.
assert.equal(reorderOffer(auto, 'video', null), auto)
assert.equal(reorderOffer(offer(video, audio).replace(/\r\n/g, '\n'), 'video', null).includes('\r'), false)
const huge = 'a=x\r\n'.repeat(70000)
assert.equal(reorderOffer(huge, 'video', null), huge)
for (const odd of ['', 'v=0', 'm=video', 'm=video 9 X 96', 'm=video 9 X 96 abc', null, undefined, 5]) {
  assert.doesNotThrow(() => reorderOffer(odd, 'video', 'video/H264'))
}
assert.equal(reorderOffer(offer(video), 'text', null), offer(video))

// The generated ones.
let seed = 0x9e3779b9
const rand = (n) => { seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0; return seed % n }
const pick = (list) => list[rand(list.length)]
const names = ['VP8', 'VP9', 'H264', 'H265', 'AV1', 'opus', 'PCMU', 'PCMA', 'G722', 'red', 'ulpfec', 'flexfec-03', 'CN', 'telephone-event', 'weird']
for (let n = 0; n < 20000; n++) {
  const kind = pick(['video', 'audio'])
  const count = rand(14)
  const types = []
  while (types.length < count) { const t = 96 + rand(30); if (!types.includes(t)) types.push(t) }
  const body = []
  const sections = []
  for (const type of types) {
    const codec = pick(names)
    if (rand(10)) body.push(`a=rtpmap:${type} ${codec}/90000`)
    if (rand(3)) body.push(`a=fmtp:${type} ${pick(['packetization-mode=1', 'packetization-mode=0', 'profile-id=0', 'x=y'])}`)
    if (rand(4) === 0 && types.length > 1) body.push(`a=fmtp:${type} apt=${pick(types)}`)
    if (rand(4) === 0) body.push(`a=rtcp-fb:${type} nack`)
  }
  const other = [media(kind === 'video' ? 'audio' : 'video', [40, 0]), 'a=rtpmap:40 opus/48000/2']
  sections.push([media(kind, types), 'a=mid:0', ...body], other)
  if (rand(5) === 0) sections.reverse()
  const sdp = offer(...sections)
  const want = rand(3) === 0 ? `${kind}/${pick(names)}` : null
  const out = reorderOffer(sdp, kind, want)
  assert.equal(typeof out, 'string')
  assert.ok(out.length <= sdp.length, 'an offer only ever shrinks')
  assert.equal(reorderOffer(out, kind, want), out, `idempotent: ${JSON.stringify(sdp)}`)
  const before = typesOf(sdp, kind)
  const after = typesOf(out, kind)
  assert.ok(after.every((t) => before.includes(t)), 'no payload type invented')
  assert.equal(new Set(after).size, after.length, 'no payload type twice')
  if (!want) assert.deepEqual([...after].sort(), [...before].sort(), 'nothing dropped when not pinned')
  const foreign = kind === 'video' ? 'audio' : 'video'
  assert.deepEqual(typesOf(out, foreign), typesOf(sdp, foreign), 'the other media is untouched')
  // every payload type still listed has its lines; none dropped keeps one
  for (const line of out.split('\r\n')) {
    const own = /^a=(?:rtpmap|fmtp):(\d+)\s/.exec(line)
    if (own && before.includes(own[1])) assert.ok(after.includes(own[1]), `a line of a dropped type: ${line}`)
  }
}
// A section refused by its port, or made inactive (the one that tags the bundle).
assert.deepEqual([...window.OXWhip.rejectedKinds('v=0\r\nm=video 9 X 96\r\na=inactive\r\nm=audio 9 X 111\r\na=recvonly\r\n')], ['video'])
assert.deepEqual([...window.OXWhip.rejectedKinds('m=audio 0 X 111\r\nm=video 9 X 96\r\na=recvonly\r\n')], ['audio'])

console.log('whip_parts: every case and 20000 generated offers hold')

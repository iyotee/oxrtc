// The pure half of the player's Talk control (talk_parts.js), with no browser:
// `node talk_parts.mjs` exits 0 when every case holds. The control itself is
// proven in a browser by talk_page.mjs.
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import vm from 'node:vm'
import assert from 'node:assert/strict'

const here = dirname(fileURLToPath(import.meta.url))
const window = {}
vm.runInNewContext(readFileSync(join(here, '..', '..', 'src', 'web', 'talk_parts.js'), 'utf8'), { window })
const T = window.OXTalkParts

// What the microphone is asked for.
const asked = T.constraints('')
assert.equal(asked.video, false)
assert.deepEqual({ ...asked.audio }, { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 })
assert.equal(T.constraints('abc').audio.deviceId.exact, 'abc')

// Every state the server sends (crates/api/src/talk_state.rs), and nothing else.
assert.deepEqual({ ...T.stateLine({ state: 'idle' }) }, { kind: 'ok', text: 'Microphone connected: speak now.', over: false })
assert.equal(T.stateLine({ state: 'opening' }).over, false)
assert.match(T.stateLine({ state: 'active', speaker: 'PCMA 8000 Hz' }).text, /PCMA 8000 Hz/)
assert.equal(T.stateLine({ state: 'active' }).text, 'Talking to the camera.')
assert.equal(T.stateLine({ state: 'ended', reason: 'the page hung up' }).over, true)
assert.equal(T.stateLine({ state: 'ended', reason: 'taken over by a newer line' }).text, 'Another page took the speaker over.')
const no = T.stateLine({ state: 'unavailable', reason: 'no speaker: no source of cam has one' })
assert.equal(no.kind, 'bad')
assert.equal(no.over, true)
assert.equal(no.text, 'Talk is not possible: no speaker: no source of cam has one.')
assert.match(T.stateLine({ state: 'unavailable' }).text, /no reason given/)
for (const value of [null, undefined, {}, { state: 'other' }, { state: 7 }, 'idle']) assert.equal(T.stateLine(value), null)

// A stream with no speaker refuses a microphone's offer whole, as an `error`.
assert.deepEqual({ ...T.errorLine('webrtc/offer: streams: no speaker: the camera has no speaker.') },
  { kind: 'bad', text: 'Talk is not possible: no speaker: the camera has no speaker.', over: true })
assert.equal(T.errorLine('').text, 'Talk is not possible: the server refused the microphone.')

// A click toggles; a press held past HOLD_MS is push-to-talk.
assert.equal(T.pressed(false), 'start')
assert.equal(T.pressed(true), 'stop')
const press = { at: 1000, started: true }
assert.equal(T.released(press, 1000 + T.HOLD_MS - 1), 'keep')
assert.equal(T.released(press, 1000 + T.HOLD_MS), 'stop')
assert.equal(T.released(null, 99999), 'keep')
assert.equal(T.released({ at: 0, started: false }, 99999), 'keep')

// The meter: silence is 0, full scale 1, -30 dB half way, never outside 0..1.
assert.equal(T.level([]), 0)
assert.equal(T.level(new Float32Array(64)), 0)
assert.equal(T.level([1, -1, 1, -1]), 1)
assert.ok(Math.abs(T.level([Math.pow(10, -30 / 20)]) - 0.5) < 1e-6)
assert.equal(T.level([4, 4]), 1)
assert.equal(T.level([1e-9]), 0)
assert.equal(T.level([NaN]), 0)

// Space talks on the page and on the Talk button, not where Space means something else.
const button = { tagName: 'BUTTON' }
assert.equal(T.spaceTalks(null, button), true)
assert.equal(T.spaceTalks(button, button), true)
assert.equal(T.spaceTalks({ tagName: 'MAIN' }, button), true)
for (const tagName of ['INPUT', 'TEXTAREA', 'SELECT', 'BUTTON', 'A', 'SUMMARY', 'VIDEO']) assert.equal(T.spaceTalks({ tagName }, button), false, tagName)
assert.equal(T.spaceTalks({ tagName: 'DIV', isContentEditable: true }, button), false)

// The microphones of the device list, named or numbered.
const listed = T.microphones([
  { kind: 'videoinput', deviceId: 'v', label: 'Camera' },
  { kind: 'audioinput', deviceId: 'a', label: 'Headset' },
  { kind: 'audioinput', deviceId: 'b', label: '' },
  { kind: 'audiooutput', deviceId: 'o', label: 'Speaker' },
])
assert.deepEqual(listed.map(d => ({ ...d })), [{ id: 'a', name: 'Headset' }, { id: 'b', name: 'Microphone 2' }])
assert.equal(T.microphones(undefined).length, 0)
console.log('talk_parts: all cases hold')

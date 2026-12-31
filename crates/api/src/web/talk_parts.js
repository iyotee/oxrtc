// The pure half of the player's Talk control (talk.js): the words for each
// state the server tells a page of its microphone (/api/ws `talk` messages),
// what a press of the button or of Space does, and the level the meter shows.
// No DOM, no network: the page and the tests call these alone.
'use strict';

(function () {
  /** A press held longer than this is push-to-talk: releasing it stops. */
  const HOLD_MS = 350;

  /** The quietest level the meter shows, in dB below full scale. */
  const FLOOR_DB = -60;

  /**
   * What the page asks the microphone for: the browser's own echo
   * cancellation (the camera's sound plays on the same page), noise
   * suppression and gain control, one channel (a camera's speaker has one).
   */
  function constraints(deviceId) {
    const audio = { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 };
    if (deviceId) audio.deviceId = { exact: deviceId };
    return { audio, video: false };
  }

  /**
   * The line to show for the server's `talk` value, `{kind, text, over}`:
   * `kind` is info, ok, warn or bad; `over` is true when the microphone's line
   * has ended and the page closes it. Null for a value this page does not know.
   */
  function stateLine(value) {
    if (!value || typeof value.state !== 'string') return null;
    const reason = typeof value.reason === 'string' && value.reason ? value.reason : 'no reason given';
    switch (value.state) {
      case 'idle':
        return { kind: 'ok', text: 'Microphone connected: speak now.', over: false };
      case 'opening':
        return { kind: 'info', text: 'Opening the camera\'s speaker...', over: false };
      case 'active':
        return { kind: 'ok', text: 'Talking to the camera' + (value.speaker ? ' (' + value.speaker + ')' : '') + '.', over: false };
      case 'ended':
        return /taken over/i.test(reason)
          ? { kind: 'warn', text: 'Another page took the speaker over.', over: true }
          : { kind: 'warn', text: 'The talk ended: ' + reason + '.', over: true };
      case 'unavailable':
        return { kind: 'bad', text: 'Talk is not possible: ' + reason + '.', over: true };
      default:
        return null;
    }
  }

  /**
   * The line for the server's `error` to a microphone's offer: a stream with
   * no speaker refuses such an offer whole, as it has nothing else to answer.
   */
  function errorLine(value) {
    const said = String(value || 'the server refused the microphone');
    const reason = said.replace(/^webrtc\/offer: /, '').replace(/^streams: /, '').replace(/\.$/, '');
    return { kind: 'bad', text: 'Talk is not possible: ' + reason + '.', over: true };
  }

  /** What a press does: `start` when nothing is on, `stop` when it is. */
  function pressed(on) {
    return on ? 'stop' : 'start';
  }

  /**
   * What releasing a press of the button does: `stop` when the press started
   * the microphone and was held (push-to-talk), `keep` otherwise (a click
   * toggles). Space is push-to-talk only.
   */
  function released(press, now) {
    return press && press.started && now - press.at >= HOLD_MS ? 'stop' : 'keep';
  }

  /** The level of `samples` (floats in -1..1) as the meter's value, 0..1. */
  function level(samples) {
    if (!samples || !samples.length) return 0;
    let sum = 0;
    for (let i = 0; i < samples.length; i++) sum += samples[i] * samples[i];
    const rms = Math.sqrt(sum / samples.length);
    if (!(rms > 0)) return 0;
    const db = 20 * Math.log10(rms);
    return Math.min(1, Math.max(0, 1 - db / FLOOR_DB));
  }

  /**
   * Whether Space pressed on `target` (the event's element) talks: not while
   * another control has the focus, where Space keeps its own meaning.
   */
  function spaceTalks(target, button) {
    if (!target || target === button) return true;
    const tag = String(target.tagName || '').toUpperCase();
    if (target.isContentEditable) return false;
    return !['INPUT', 'TEXTAREA', 'SELECT', 'BUTTON', 'A', 'SUMMARY', 'VIDEO'].includes(tag);
  }

  /** The names of the microphones, a numbered one for a device the browser does not name. */
  function microphones(devices) {
    return (devices || []).filter(d => d.kind === 'audioinput').map((d, i) => ({ id: d.deviceId, name: d.label || 'Microphone ' + (i + 1) }));
  }

  window.OXTalkParts = { HOLD_MS, constraints, stateLine, errorLine, pressed, released, level, spaceTalks, microphones };
})();

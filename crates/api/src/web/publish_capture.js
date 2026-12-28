// What the publish page asks the browser for: the camera and microphone
// (`getUserMedia`), the screen and its sound (`getDisplayMedia`), the screen's
// sound mixed with the microphone through an `AudioContext`, and the plain-words
// reading of the errors those calls throw. `nodes` is the page's form (publish.js).
'use strict';

(function () {
  const num = node => {
    const value = Number(node.value);
    return Number.isFinite(value) && value > 0 ? value : 0;
  };

  function videoConstraints(nodes) {
    const out = {};
    if (num(nodes.width)) out.width = { ideal: num(nodes.width) };
    if (num(nodes.height)) out.height = { ideal: num(nodes.height) };
    if (num(nodes.fps)) out.frameRate = { ideal: num(nodes.fps) };
    return out;
  }

  function audioConstraints(nodes) {
    return {
      echoCancellation: nodes.echo.checked,
      noiseSuppression: nodes.noise.checked,
      autoGainControl: nodes.gain.checked,
    };
  }

  /** What went wrong asking for a device or a screen, in plain words. */
  function captureError(error) {
    const name = error && error.name;
    if (name === 'NotAllowedError') {
      return 'The browser (or the operating system) did not let this page use the camera, microphone or screen. Allow it in the site settings next to the address, then press Start again.';
    }
    if (name === 'NotFoundError') return 'No camera or microphone was found. Plug one in, or choose another source.';
    if (name === 'NotReadableError') return 'The device is in use by another program, or the system refused it. Close the other program and try again.';
    if (name === 'OverconstrainedError') return 'This device cannot do what the settings ask' + (error.constraint ? ' (' + error.constraint + ')' : '') + '. Clear the width, height and frame rate and try again.';
    if (name === 'AbortError') return 'The browser stopped the request before it finished.';
    if (name === 'SecurityError') return 'The browser refused the request for security reasons: ' + (error.message || '') ;
    return (error && error.message) || String(error);
  }

  /**
   * The stream to publish, from the sources chosen; throws what `captureError`
   * reads. `only` ('video' or 'audio') asks for that kind alone, to switch a
   * source while publishing. The screen is asked for first: Firefox and Safari
   * want the click that started this to still be fresh when they show their
   * picker, and a camera's permission prompt in front of it would spend it.
   */
  async function capture(nodes, only) {
    const videoKind = only === 'audio' ? 'none' : nodes['video-source'].value;
    const audioKind = only === 'video' ? 'none' : nodes['audio-source'].value;
    const devices = navigator.mediaDevices;
    const stream = new MediaStream();
    const owned = [];
    const wantsSound = audioKind === 'screen' || audioKind === 'both';
    let screen = null;
    if (videoKind === 'screen') {
      screen = await devices.getDisplayMedia({ video: videoConstraints(nodes), audio: wantsSound });
      owned.push(...screen.getTracks());
      screen.getVideoTracks().forEach(t => stream.addTrack(t));
    }
    const screenSound = screen ? screen.getAudioTracks()[0] || null : null;
    if (wantsSound && !screenSound) {
      owned.forEach(t => t.stop());
      throw new Error('The browser shared no sound with the screen. Choose a tab or the whole screen and tick the box that shares its sound; Firefox and Safari cannot share it.');
    }
    const want = { video: false, audio: false };
    if (videoKind === 'camera') {
      const constraints = videoConstraints(nodes);
      // A facing mode (a phone's front or back camera) takes the place of a chosen device.
      if (nodes.facing.value) constraints.facingMode = { ideal: nodes.facing.value };
      else if (nodes.camera.value) constraints.deviceId = { exact: nodes.camera.value };
      want.video = constraints;
    }
    const wantsMic = audioKind === 'microphone' || audioKind === 'both';
    if (wantsMic) {
      want.audio = audioConstraints(nodes);
      if (nodes.microphone.value) want.audio.deviceId = { exact: nodes.microphone.value };
    }
    let mic = null;
    if (want.video || want.audio) {
      let got;
      try {
        got = await devices.getUserMedia({ video: want.video, audio: want.audio });
      } catch (error) {
        owned.forEach(t => t.stop());
        throw error;
      }
      owned.push(...got.getTracks());
      if (want.video) got.getVideoTracks().forEach(t => stream.addTrack(t));
      if (wantsMic) mic = got.getAudioTracks()[0] || null;
    }
    let context = null;
    if (audioKind === 'screen') stream.addTrack(screenSound);
    else if (audioKind === 'microphone' && mic) stream.addTrack(mic);
    else if (audioKind === 'both' && mic && screenSound) {
      // Two sounds become one: the stream carries a single audio track.
      context = new AudioContext();
      const out = context.createMediaStreamDestination();
      context.createMediaStreamSource(new MediaStream([mic])).connect(out);
      context.createMediaStreamSource(new MediaStream([screenSound])).connect(out);
      if (context.state === 'suspended') await context.resume();
      const mixed = out.stream.getAudioTracks()[0];
      owned.push(mixed);
      stream.addTrack(mixed);
    }
    if (!stream.getTracks().length) {
      throw new Error('There is nothing to publish: choose a picture or a sound source.');
    }
    return { stream, owned, context };
  }

  window.OXCapture = { capture, captureError };
})();

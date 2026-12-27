// What the publishing browser (whip_publisher.mjs) puts in every page it opens - the bench's own and the
// servers' own publish pages (go2rtc's webrtc.html, MediaMTX's /<name>/publish) - before the page runs, so
// that a publisher is measured the same way whoever wrote the page.
//
// A classic script, injected as text after `globalThis.__benchConfig = {...}` (codec, bitrateKbps,
// referenceWidth) and clients/framecode.js. It
//   - records every RTCPeerConnection the page makes: when its offer was set, when it connected, its states;
//   - pins the video codec to H.264 before an offer is made (`codec: 'h264'`; any other value leaves the
//     browser's own preference alone - the "unpinned" rows) and holds the video sender to `bitrateKbps`
//     once an answer is applied: the publisher sends one encoding to every server (equal bits);
//   - keeps the video track a page obtains from getUserMedia and shows a clone of it in a small <video>,
//     reading the 12-bit frame code of every picture it presents with the wall clock: when a picture of the
//     camera is on the browser's screen, the emitter's clock of the whole run (the viewers' latency is read
//     against it, as the L01 method does against the camera server);
//   - reads getStats() of each connection every second (what was sent, at what rate, why it was held).
;(function (root) {
  if (root.__benchHooks) return
  const config = root.__benchConfig || {}
  const wall = now => performance.timeOrigin + (now === undefined ? performance.now() : now)
  const MAX_LOCAL = 400000
  const state = (root.__benchHooks = { config, pcs: [], local: [], capture: null, errors: [] })
  const fail = (where, e) => state.errors.length < 40 && state.errors.push(`${where}: ${String(e).slice(0, 160)}`)

  const pinH264 = pc => {
    if (config.codec !== 'h264') return
    for (const t of pc.getTransceivers()) {
      const kind = (t.sender && t.sender.track && t.sender.track.kind) || (t.receiver && t.receiver.track.kind)
      if (kind !== 'video' || !t.setCodecPreferences) continue
      try {
        const all = RTCRtpSender.getCapabilities('video').codecs
        const h264 = all.filter(c => /h264/i.test(c.mimeType))
        const aux = all.filter(c => /rtx|red|ulpfec|flexfec/i.test(c.mimeType))
        if (h264.length) t.setCodecPreferences([...h264, ...aux])
      } catch (e) {
        fail('pin h264', e)
      }
    }
  }

  const hold = async pc => {
    if (!config.bitrateKbps) return
    for (const s of pc.getSenders()) {
      if (!s.track) continue
      try {
        const p = s.getParameters()
        if (!p.encodings || !p.encodings.length) p.encodings = [{}]
        if (s.track.kind === 'video') p.encodings[0].maxBitrate = config.bitrateKbps * 1000
        await s.setParameters(p)
      } catch (e) {
        fail('hold bitrate', e)
      }
    }
  }

  const Native = root.RTCPeerConnection
  const Wrapped = function (...args) {
    const pc = new Native(...args)
    const rec = { createdAt: wall(), offerAt: null, answeredAt: null, connectedAt: null, closedAt: null, states: [], stats: [] }
    Object.defineProperty(rec, 'pc', { value: pc, enumerable: false })
    pc.__bench = rec
    state.pcs.push(rec)
    pc.addEventListener('connectionstatechange', () => {
      if (rec.states.length < 40) rec.states.push([wall(), pc.connectionState])
      if (pc.connectionState === 'connected' && rec.connectedAt === null) rec.connectedAt = wall()
      if (pc.connectionState === 'closed' && rec.closedAt === null) rec.closedAt = wall()
    })
    const setLocal = pc.setLocalDescription.bind(pc)
    pc.setLocalDescription = (...a) => {
      if (rec.offerAt === null) rec.offerAt = wall()
      return setLocal(...a)
    }
    const createOffer = pc.createOffer.bind(pc)
    pc.createOffer = (...a) => {
      pinH264(pc)
      return createOffer(...a)
    }
    const setRemote = pc.setRemoteDescription.bind(pc)
    pc.setRemoteDescription = async (...a) => {
      const out = await setRemote(...a)
      if (rec.answeredAt === null) rec.answeredAt = wall()
      await hold(pc)
      return out
    }
    return pc
  }
  Wrapped.prototype = Native.prototype
  Wrapped.generateCertificate = Native.generateCertificate
  root.RTCPeerConnection = Wrapped

  // The camera, as the page's own preview would show it.
  const readLocal = track => {
    const fc = root.benchFrameCode
    const video = document.createElement('video')
    video.muted = true
    video.autoplay = true
    video.playsInline = true
    video.style.cssText = 'position:fixed;left:0;top:0;width:160px;height:90px;opacity:0.01;pointer-events:none'
    video.srcObject = new MediaStream([track.clone()])
    ;(document.body || document.documentElement).appendChild(video)
    const canvas = document.createElement('canvas')
    const ctx = canvas.getContext('2d', { willReadFrequently: true })
    const onFrame = now => {
      const vw = video.videoWidth
      if (vw && fc && state.local.length < MAX_LOCAL) {
        const band = fc.bandSize(vw, config.referenceWidth || vw)
        if (canvas.width !== band.width || canvas.height !== band.height) {
          canvas.width = band.width
          canvas.height = band.height
        }
        ctx.drawImage(video, 0, 0, band.width, band.height, 0, 0, band.width, band.height)
        const px = ctx.getImageData(0, 0, band.width, band.height).data
        state.local.push([Math.round(wall(now) * 10) / 10, fc.decodeRgba(px, band.width, vw, config.referenceWidth || vw)])
      }
      video.requestVideoFrameCallback(onFrame)
    }
    video.requestVideoFrameCallback(onFrame)
  }

  const media = navigator.mediaDevices
  if (media && media.getUserMedia) {
    const getUserMedia = media.getUserMedia.bind(media)
    media.getUserMedia = async constraints => {
      const stream = await getUserMedia(constraints)
      const video = stream.getVideoTracks()[0]
      if (video && !state.capture) {
        const settings = video.getSettings()
        state.capture = { width: settings.width, height: settings.height, frameRate: settings.frameRate, at: wall() }
        try {
          readLocal(video)
        } catch (e) {
          fail('read local', e)
        }
      }
      return stream
    }
  }

  const statsOf = async (pc, rec) => {
    const report = await pc.getStats()
    const codecs = {}
    report.forEach(s => {
      if (s.type === 'codec') codecs[s.id] = s.mimeType
    })
    const at = wall()
    report.forEach(s => {
      const keep = { wall: at, type: s.type }
      let keys = []
      if (s.type === 'outbound-rtp') {
        keep.kind = s.kind
        keep.codec = codecs[s.codecId]
        keys = ['bytesSent', 'packetsSent', 'framesEncoded', 'framesSent', 'keyFramesEncoded', 'frameWidth',
          'frameHeight', 'framesPerSecond', 'targetBitrate', 'qualityLimitationReason', 'totalEncodeTime',
          'encoderImplementation', 'nackCount', 'pliCount', 'firCount', 'retransmittedPacketsSent',
          'totalPacketSendDelay']
      } else if (s.type === 'remote-inbound-rtp') {
        keep.kind = s.kind
        keys = ['roundTripTime', 'jitter', 'packetsLost', 'fractionLost']
      } else if (s.type === 'candidate-pair' && s.nominated) {
        keys = ['currentRoundTripTime', 'availableOutgoingBitrate']
      } else return
      for (const k of keys) if (s[k] !== undefined) keep[k] = s[k]
      if (rec.stats.length < 4000) rec.stats.push(keep)
    })
  }
  setInterval(() => {
    for (const rec of state.pcs) {
      const pc = rec.pc
      if (pc && rec.connectedAt !== null && pc.connectionState === 'connected') statsOf(pc, rec).catch(e => fail('stats', e))
    }
  }, 1000)
  root.__benchSnapshot = () => ({
    config,
    capture: state.capture,
    local: state.local,
    errors: state.errors,
    pcs: state.pcs.map(rec => ({ ...rec })),
  })
})(globalThis)

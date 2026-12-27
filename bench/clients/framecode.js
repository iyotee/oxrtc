// The frame-code reader of the browser probe - the JavaScript twin of
// bench/framecode.py (decode_rgba). Both must read the same code from the same
// pixels: tests/test_framecode.py runs this file under Node against the Python
// decoder, so a change to one without the other fails the tests.
//
// A classic script (no module syntax): the probe injects it into the page as
// text, and the test loads it with node:vm.
;(function (root) {
  const BITS = 12
  const SQUARE = 36

  // pixels: RGBA bytes of the top-left band, `width` pixels per row.
  // videoWidth: the decoded picture's width; referenceWidth: the width the code
  // was burnt at (the camera's main stream). Returns -1 when unreadable.
  function decodeRgba(pixels, width, videoWidth, referenceWidth) {
    if (!(videoWidth > 0) || !(referenceWidth > 0) || !(width > 0)) return -1
    const square = (SQUARE * videoWidth) / referenceWidth
    const y = Math.floor(0.5 * square)
    let value = 0
    for (let bit = 0; bit < BITS; bit++) {
      const x = Math.floor((bit + 0.5) * square)
      if (x >= width) return -1
      const i = (y * width + x) * 4
      if (i + 2 >= pixels.length) return -1
      if ((pixels[i] + pixels[i + 1] + pixels[i + 2]) / 3 > 128) value |= 1 << bit
    }
    return value
  }

  // The band to read, in the decoded picture's pixels.
  function bandSize(videoWidth, referenceWidth) {
    const square = (SQUARE * videoWidth) / referenceWidth
    return { width: Math.ceil(BITS * square), height: Math.ceil(square) }
  }

  // What a presented picture is (F24B1): `camera` when every code square is black or white (and not all of
  // one flat colour), `slate` when every square is the same mid-grey, `dark` when every square is near black,
  // `other` for the rest. The twin of
  // framecode.classify_rgba: tests/test_framecode.py runs both on the same pixels.
  const DARK = 64
  const LIGHT = 192
  const DARK_FLAT = 32
  const SLATE_LOW = 72
  const SLATE_HIGH = 184
  const SLATE_SPREAD = 40

  function classifyRgba(pixels, width, videoWidth, referenceWidth) {
    if (!(videoWidth > 0) || !(referenceWidth > 0) || !(width > 0)) return 'other'
    const square = (SQUARE * videoWidth) / referenceWidth
    const y = Math.floor(0.5 * square)
    const luma = []
    for (let bit = 0; bit < BITS; bit++) {
      const x = Math.floor((bit + 0.5) * square)
      const i = (y * width + x) * 4
      if (x >= width || i + 2 >= pixels.length) return 'other'
      luma.push((pixels[i] + pixels[i + 1] + pixels[i + 2]) / 3)
    }
    if (luma.every(s => s <= DARK || s >= LIGHT)) {
      if (luma.some(s => s <= DARK) && luma.some(s => s >= LIGHT)) return 'camera'
      return luma.every(s => s <= DARK_FLAT) ? 'dark' : 'other'
    }
    if (luma.every(s => s >= SLATE_LOW && s <= SLATE_HIGH) && Math.max(...luma) - Math.min(...luma) <= SLATE_SPREAD)
      return 'slate'
    return 'other'
  }

  root.benchFrameCode = { BITS, SQUARE, decodeRgba, bandSize, classifyRgba }
})(globalThis)

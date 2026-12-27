// The probe's getStats() readings, bounded (SK2). One reading per second per
// viewer is about 1.2 KB with a picture and a sound track: 105 MB a viewer over
// the 24 h of S01, a billion bytes for its ten viewers, which the page holds
// in memory and JSON.stringify must then write as one string - V8 refuses a
// string past 2^29 - 24 characters, so the whole run's measurements would be
// lost at its very end. Up to `cap` readings every one is kept (every other
// scenario lasts far less than the default cap); at `cap` the record is thinned
// to every second reading and the spacing doubles, so a run of any length ends
// with between cap/2 and cap evenly spaced readings and the LAST reading
// always: the counters are cumulative, so thinning loses only resolution, and
// the analysis reads the last reading and the second half.
//
// A classic script (no module syntax): the probe injects it into the page as
// text (as framecode.js), and tests/test_ticks.py loads it with node:vm.
;(function (root) {
  function createTickKeeper(cap) {
    const limit = Math.max(2, Math.floor(cap / 2) * 2)
    let kept = [] // one entry per kept tick: the array of readings of that tick
    let stride = 1 // one tick in `stride` is kept
    let count = 0 // ticks seen
    let latest = null // the newest tick, kept or not

    return {
      // `readings`: what one tick read (an array: a picture and a sound track).
      add(readings) {
        latest = readings
        if (count % stride === 0) {
          kept.push(readings)
          if (kept.length >= limit) {
            kept = kept.filter((_, i) => i % 2 === 0)
            stride *= 2
          }
        }
        count += 1
      },
      // Every kept reading in time order, then the newest tick if thinning dropped it.
      flat() {
        const ticks = latest !== null && kept[kept.length - 1] !== latest ? [...kept, latest] : kept
        return ticks.flat()
      },
      // Seconds between kept ticks, in ticks (1 until the first thinning).
      get stride() {
        return stride
      },
      get seen() {
        return count
      },
    }
  }

  root.benchTicks = { createTickKeeper }
})(globalThis)

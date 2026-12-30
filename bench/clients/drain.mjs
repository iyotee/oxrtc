// The probe's result, out of the page in pieces (SK2). Returned by one
// page.evaluate, a day of ten viewers (200,000 frames and thousands of
// getStats() readings each) does not arrive: measured with headless Edge,
// three viewers take 30 s and ten fail with "Execution context was destroyed",
// so a 24 h run ended with no result at all. Here the page keeps the result,
// hands over everything but the two long lists, then each list in slices, each
// as one JSON string (a string crosses the protocol far faster than a graph of
// objects).

export const CHUNK = 20000
const LONG = ['frames', 'stats']

// Stops the viewers (window.__benchStop) and returns what it returned, or null
// when the page never set it up. `page` needs only Playwright's
// evaluate(function, argument).
export async function drain(page, chunk = CHUNK) {
  const head = await page.evaluate(long => {
    const result = window.__benchStop ? window.__benchStop() : null
    if (!result) return null
    window.__benchResult = result
    const viewers = result.viewers.map(v => ({ ...v, ...Object.fromEntries(long.map(k => [k, []])) }))
    return JSON.stringify({ ...result, viewers })
  }, LONG)
  if (head === null) return null
  const out = JSON.parse(head)
  for (let i = 0; i < out.viewers.length; i++) {
    for (const key of LONG) {
      const list = []
      for (let from = 0; ; from += chunk) {
        const text = await page.evaluate(
          ([i, key, from, n]) => JSON.stringify((window.__benchResult.viewers[i][key] || []).slice(from, from + n)),
          [i, key, from, chunk])
        const part = JSON.parse(text)
        for (const item of part) list.push(item)
        if (part.length < chunk) break
      }
      out.viewers[i][key] = list
    }
  }
  return out
}

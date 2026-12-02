// Where a probe finds Playwright: the package.json of the openIVR frontend, whose node_modules
// holds it. OXRTC_PLAYWRIGHT_FROM names it; without it the folders above the probe are searched
// for an openIVR/frontend/package.json beside the repository, so that a clone in a lane's own
// folder (K:/LABS/CascadeProjects/oxrtc-lanes/<lane>) finds the same copy as the main one.
import { existsSync } from 'node:fs'
import { dirname, join } from 'node:path'

const LEVELS = 6

export function playwrightFrom(here, env = process.env) {
  if (env.OXRTC_PLAYWRIGHT_FROM) return env.OXRTC_PLAYWRIGHT_FROM
  let dir = here
  for (let i = 0; i < LEVELS; i++) {
    const candidate = join(dir, 'openIVR', 'frontend', 'package.json')
    if (existsSync(candidate)) return candidate
    const parent = dirname(dir)
    if (parent === dir) break
    dir = parent
  }
  return join(here, '..', '..', '..', 'openIVR', 'frontend', 'package.json')
}

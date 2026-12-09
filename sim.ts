// The scenario the dashboard replays: a machine with 18 GB, where apps hold steady with a little
// noise until a few of them grow or shrink. Everything is a function of time in seconds since the
// replay started, so history is computed rather than stored, and negative times are the baseline.

import type { AppInfo, Source } from "./source.ts"

/** A change in one app's memory: `amount` GB over `duration` seconds from `at`. */
interface Spike {
  at: number
  duration: number
  amount: number
}

interface AppSpec {
  name: string
  color: `#${string}`
  // GB held before any spike.
  base: number
  // GB held by its largest process before any spike. Spikes land in that process.
  largest: number
  processes: number
  spikes: Spike[]
  // Grouped rows drawn muted and kept at the bottom.
  group?: boolean
}

type Load = "nominal" | "high" | "crit"

const TOTAL = 18
const HIGH = 0.85
const CRIT = 0.95
const MACHINE = "macbook pro"

const APPS: readonly AppSpec[] = [
  {
    name: "Google Chrome",
    color: "#5fb98a",
    base: 3.37,
    largest: 0.68,
    processes: 24,
    spikes: [
      { at: 5, duration: 1.4, amount: 2.3 },
      { at: 26, duration: 1.1, amount: -2.4 },
    ],
  },
  { name: "Docker Desktop", color: "#4a8f6c", base: 1.98, largest: 1.41, processes: 9, spikes: [] },
  { name: "Cursor", color: "#55a882", base: 1.87, largest: 0.74, processes: 17, spikes: [] },
  { name: "kernel_task", color: "#3f7f86", base: 1.46, largest: 1.46, processes: 1, spikes: [] },
  { name: "WindowServer", color: "#4a6d9a", base: 0.83, largest: 0.83, processes: 1, spikes: [] },
  { name: "Slack", color: "#57658a", base: 0.72, largest: 0.31, processes: 6, spikes: [] },
  { name: "Figma", color: "#5f6f78", base: 0.62, largest: 0.38, processes: 5, spikes: [] },
  { name: "Claude", color: "#545b66", base: 0.57, largest: 0.29, processes: 7, spikes: [] },
  {
    name: "node",
    color: "#4b5d58",
    base: 0.45,
    largest: 0.21,
    processes: 4,
    spikes: [
      { at: 16, duration: 2.2, amount: 0.9 },
      { at: 34, duration: 1.6, amount: -0.8 },
    ],
  },
  { name: "Spotify", color: "#3e4652", base: 0.38, largest: 0.19, processes: 4, spikes: [] },
  { name: "other", color: "#2f3a3a", base: 0.28, largest: 0.06, processes: 212, spikes: [], group: true },
  { name: "system", color: "#2a3131", base: 1.56, largest: 0.4, processes: 148, spikes: [], group: true },
]

function clamp(value: number, low: number, high: number) {
  return value < low ? low : value > high ? high : value
}

function easeInOut(progress: number) {
  if (progress < 0.5) {
    return 4 * progress * progress * progress
  }
  const left = -2 * progress + 2
  return 1 - (left * left * left) / 2
}

/** How far along a spike is at `time`, 0 to 1. */
function progressOf(spike: Spike, time: number) {
  return easeInOut(clamp((time - spike.at) / spike.duration, 0, 1))
}

/** The GB the spikes added by `time`. */
function grown(app: AppSpec, time: number) {
  let sum = 0
  for (const spike of app.spikes) {
    sum += spike.amount * progressOf(spike, time)
  }
  return sum
}

/** A smooth wobble around zero, different for every app. */
function noise(index: number, time: number) {
  const phase = index * 1.37 + 0.4
  return (
    (Math.sin(time * 1.3 + phase) +
      0.6 * Math.sin(time * 2.9 + phase * 2.1) +
      0.35 * Math.sin(time * 6.7 + phase * 3.3)) /
    1.95
  )
}

/** The GB `APPS[index]` holds at `time`. */
function valueAt(index: number, time: number) {
  const app = APPS[index]
  if (!app) {
    return 0
  }
  const wobble = Math.max(0.006, app.base * 0.008)
  return Math.max(0.01, app.base + grown(app, time) + wobble * noise(index, time))
}

function usedAt(time: number) {
  let sum = 0
  for (let index = 0; index < APPS.length; index++) {
    sum += valueAt(index, time)
  }
  return sum
}

function largestAt(index: number, time: number) {
  const app = APPS[index]
  return app ? Math.max(0.01, app.largest + grown(app, time)) : 0
}

function loadOf(fraction: number): Load {
  return fraction >= CRIT ? "crit" : fraction >= HIGH ? "high" : "nominal"
}

/** The spike of `APPS[index]` running at `time`, or that ended less than `linger` s before it. */
function spikeAt(index: number, time: number, linger: number) {
  const app = APPS[index]
  if (!app) {
    return null
  }
  for (const spike of app.spikes) {
    if (time >= spike.at && time <= spike.at + spike.duration + linger) {
      return spike
    }
  }
  return null
}

/** The scenario as a source for the dashboard. */
function createScenario(): Source {
  const indexes = new Map(APPS.map((app, index) => [app.name, index]))
  const indexOf = (name: string) => indexes.get(name) ?? -1
  const rows = APPS.map(
    (app): AppInfo => ({ name: app.name, color: app.color, processes: app.processes, group: app.group ?? false }),
  )
  return {
    live: false,
    machine: MACHINE,
    total: TOTAL,
    apps: () => rows,
    value: (name, time) => valueAt(indexOf(name), time),
    used: usedAt,
    largest: (name, time) => largestAt(indexOf(name), time),
    trend: (name, time) => {
      // A spike is reported for the 4 s after it ends, like the sparkline beside it.
      const spike = spikeAt(indexOf(name), time, 4)
      if (!spike) {
        return null
      }
      return {
        amount: spike.amount * progressOf(spike, time),
        seconds: Math.min(spike.duration, time - spike.at),
      }
    },
    tick: () => {},
  }
}

export {
  APPS,
  type AppSpec,
  clamp,
  createScenario,
  CRIT,
  easeInOut,
  HIGH,
  largestAt,
  type Load,
  loadOf,
  MACHINE,
  progressOf,
  type Spike,
  spikeAt,
  TOTAL,
  usedAt,
  valueAt,
}

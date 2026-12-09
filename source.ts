// Where the dashboard's numbers come from: the scripted scenario or the machine itself. Times are
// seconds since the dashboard started; memory is in GB.

type Hex = `#${string}`

/** One row of the dashboard: an app, or a group such as "other" and "system". */
interface AppInfo {
  name: string
  color: Hex
  processes: number
  // Grouped rows are drawn muted, kept at the bottom, and never raise events.
  group?: boolean
}

/** How an app's memory moved: `amount` GB over `seconds`. */
interface Trend {
  amount: number
  seconds: number
}

interface Source {
  live: boolean
  machine: string
  // The machine's memory, in GB.
  total: number
  /** The rows to show now. */
  apps(): readonly AppInfo[]
  /** The GB an app held at `time`. */
  value(name: string, time: number): number
  /** The GB in use at `time`. */
  used(time: number): number
  /** The GB its largest process held at `time`. */
  largest(name: string, time: number): number
  /** How it is moving at `time`, or null while it holds steady. */
  trend(name: string, time: number): Trend | null
  /** Called every frame: a live source samples here. */
  tick(time: number): void
}

const PALETTE: readonly Hex[] = [
  "#5fb98a",
  "#4a8f6c",
  "#55a882",
  "#3f7f86",
  "#4a6d9a",
  "#57658a",
  "#5f6f78",
  "#545b66",
  "#4b5d58",
  "#3e4652",
]
const OTHER: Hex = "#2f3a3a"
const SYSTEM: Hex = "#2a3131"

export { type AppInfo, type Hex, OTHER, PALETTE, type Source, SYSTEM, type Trend }

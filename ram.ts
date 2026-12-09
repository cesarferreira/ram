#!/usr/bin/env node
import {
  createSpring,
  createTransition,
  drawBox,
  easeOut,
  type Frame,
  inset,
  type Key,
  matchesShortcut,
  paint,
  type Rect,
  runApp,
  type Spring,
  split,
  text,
  type Transition,
  truncate,
  widthOf,
} from "tui"
import { createLive } from "./live.ts"
import { createScenario, CRIT, HIGH, type Load, loadOf } from "./sim.ts"
import { type AppInfo, type Hex, OTHER, type Source } from "./source.ts"

const BG = "#0b0f10"
const FG = "#d5d9d6"
const MUTED = "#7b8486"
const DIM = "#454d4f"
const RULE = "#1d2426"
const BORDER = "#262e30"
const SELECTED = "#1a1a14"
const FREE = "#141a1c"
const PLOT = "#0f1517"
const FILL = "#16221e"
const GREEN = "#5fc28f"
const YELLOW = "#d9c86a"
const RED = "#e0675f"

const LOAD_COLOR: Record<Load, Hex> = { nominal: GREEN, high: YELLOW, crit: RED }
const SPARK = [".", "·", "˙"]
const EIGHTHS = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"]
// How far back the chart and the sparklines reach, in seconds.
const CHART_SPAN = 20
const SPARK_SPAN = 4
// The GB an app must grow or shrink by in SPARK_SPAN seconds to turn hot and log an event.
const HOT = 0.5
// The chart's floor, as a share of the machine's memory.
const FLOOR = 0.22

interface LogEvent {
  wall: number
  born: number
  icon: string
  color: Hex
  // The text, read each frame: a growing app's amount climbs while it grows.
  line: () => string
}

/** An app moving by more than HOT: its event, and the largest amount seen so far. */
interface Move {
  event: LogEvent
  amount: number
}

let source: Source = createScenario()
const values = new Map<string, Spring>()
const rows = new Map<string, Spring>()
const heat = new Map<string, Transition>()
const used = createSpring(0, { stiffness: 150, damping: 17 })
const reveal = createTransition(0, { duration: 900, easing: easeOut })
const selectionRow = createSpring(0, { stiffness: 300, damping: 28 })

let started = -1
// The wall clock when the replay started: events and the footer clock count from it.
let startedWall = Date.now()
let selected = ""
let events: LogEvent[] = []
let moves = new Map<string, Move>()
let lastLoad: Load = "nominal"
let order: AppInfo[] = []

/** Shows another source from the next frame, starting over. */
function use(next: Source) {
  source = next
  values.clear()
  rows.clear()
  heat.clear()
  selected = ""
  replay()
}

function replay() {
  started = -1
  events = []
  moves = new Map()
  lastLoad = loadOf(source.used(0) / source.total)
  for (const spring of values.values()) {
    spring.set(0)
  }
  for (const item of heat.values()) {
    item.set(0)
  }
  used.set(0)
  reveal.set(0)
}

function keyed<T>(map: Map<string, T>, name: string, make: () => T) {
  let item = map.get(name)
  if (!item) {
    item = make()
    map.set(name, item)
  }
  return item
}

// Colors

function channels(color: string) {
  const value = Number.parseInt(color.slice(1), 16)
  return [(value >> 16) & 255, (value >> 8) & 255, value & 255]
}

/** A color between `from` and `to`, in 16 steps, so animating it adds few styles. */
function mix(from: Hex, to: Hex, amount: number): Hex {
  const step = Math.round(Math.max(0, Math.min(1, amount)) * 16) / 16
  if (step <= 0) {
    return from
  }
  if (step >= 1) {
    return to
  }
  const a = channels(from)
  const b = channels(to)
  let out = ""
  for (let index = 0; index < 3; index++) {
    const channel = Math.round((a[index] ?? 0) + ((b[index] ?? 0) - (a[index] ?? 0)) * step)
    out += channel.toString(16).padStart(2, "0")
  }
  return `#${out}`
}

// Drawing helpers: every text carries the background it sits on.

function put(frame: Frame, x: number, y: number, value: string, fg: Hex, bg: Hex = BG, bold = false) {
  return text(frame, x, y, value, { fg, bg, bold })
}

function putRight(frame: Frame, end: number, y: number, value: string, fg: Hex, bg: Hex = BG) {
  return put(frame, end - widthOf(value), y, value, fg, bg)
}

function rule(frame: Frame, x: number, y: number, columns: number, color: Hex = RULE) {
  if (columns > 0) {
    put(frame, x, y, "─".repeat(columns), color)
  }
}

function gb(value: number) {
  return value.toFixed(2)
}

function signed(value: number, digits = 1) {
  return `${value >= 0 ? "+" : "−"}${Math.abs(value).toFixed(digits)}`
}

function clock(wall: number) {
  const date = new Date(wall)
  const two = (value: number) => String(value).padStart(2, "0")
  return `${two(date.getHours())}:${two(date.getMinutes())}:${two(date.getSeconds())}`
}

function totalLabel() {
  return String(Math.round(source.total))
}

// The model, read at the frame's time

// The apps that didn't fit on the screen this frame: they're shown together as "other".
let folded: AppInfo[] = []

/** The GB a row holds: "other" includes the apps folded into it. */
function valueOf(name: string, time: number) {
  let value = source.value(name, time)
  if (name === "other") {
    for (const app of folded) {
      value += source.value(app.name, time)
    }
  }
  return value
}

function largestOf(name: string, time: number) {
  let largest = source.largest(name, time)
  if (name === "other") {
    for (const app of folded) {
      largest = Math.max(largest, source.largest(app.name, time))
    }
  }
  return largest
}

function deltaOf(name: string, time: number) {
  return valueOf(name, time) - valueOf(name, time - SPARK_SPAN)
}

/** Logs an app that moves by more than HOT once per move, and every change of load. */
function track(time: number, born: number) {
  const wall = startedWall + time * 1000
  for (const app of source.apps()) {
    if (app.group) {
      continue
    }
    const delta = deltaOf(app.name, time)
    const amount = source.trend(app.name, time)?.amount ?? delta
    const move = moves.get(app.name)
    if (move) {
      if (Math.abs(amount) > Math.abs(move.amount) && Math.sign(amount) === Math.sign(move.amount)) {
        move.amount = amount
      }
      if (Math.abs(delta) < HOT * 0.4) {
        moves.delete(app.name)
      }
    } else if (Math.abs(delta) > HOT) {
      const up = delta > 0
      const next: Move = {
        amount,
        event: {
          wall,
          born,
          icon: up ? "▲" : "▼",
          color: up ? YELLOW : GREEN,
          line: () => `${app.name} ${signed(next.amount)} GB`,
        },
      }
      moves.set(app.name, next)
      events.push(next.event)
    }
  }
  const load = loadOf(source.used(time) / source.total)
  if (load !== lastLoad) {
    const from = lastLoad
    events.push({ wall, born, icon: "●", color: LOAD_COLOR[load], line: () => `load ${from} → ${load}` })
    lastLoad = load
  }
}

/**
 * Apps by memory in at most `room` rows, the grouped rows last. Apps that don't fit are folded into
 * "other", so the list fills the screen without scrolling.
 */
function rank(time: number, room: number) {
  const apps = source.apps()
  const current = new Map(apps.map((app) => [app.name, source.value(app.name, time)]))
  let listed = apps.filter((app) => !app.group)
  listed.sort((left, right) => (current.get(right.name) ?? 0) - (current.get(left.name) ?? 0))
  let groups = apps.filter((app) => app.group)
  folded = []
  if (listed.length + groups.length > room) {
    const hasOther = groups.some((app) => app.name === "other")
    const keep = Math.max(1, room - groups.length - (hasOther ? 0 : 1))
    folded = listed.slice(keep)
    listed = listed.slice(0, keep)
    let processes = 0
    for (const app of folded) {
      processes += app.processes
    }
    const other = groups.find((app) => app.name === "other")
    const merged: AppInfo = {
      name: "other",
      color: other?.color ?? OTHER,
      processes: (other?.processes ?? 0) + processes,
      group: true,
    }
    groups = [merged, ...groups.filter((app) => app.name !== "other")]
  }
  return [...listed, ...groups]
}

/** How the apps panel splits its rows: the list, and the inspector under it. */
function listLayout(rows: number) {
  const footer = rows >= 10 ? 5 : rows >= 7 ? 2 : 0
  return { footer, room: Math.max(1, rows - 2 - footer) }
}

// Sections

function drawHeader(frame: Frame, area: Rect, time: number) {
  let x = put(frame, area.x, area.y, "MEMORY", FG, BG, true)
  x = put(frame, x + 2, area.y, `/  ${source.machine} · ${totalLabel()} GB`, MUTED)
  if (source.live) {
    put(frame, x + 3, area.y, "live", GREEN)
  }
  const load = loadOf(source.used(time) / source.total)
  const color = LOAD_COLOR[load]
  const label = load.toUpperCase()
  const pulse = load === "nominal" ? 1 : 0.55 + 0.45 * Math.sin(frame.time / 260)
  const end = area.x + area.columns
  put(frame, end - widthOf(label), area.y, label, color)
  put(frame, end - widthOf(label) - 2, area.y, "●", mix(BG, color, pulse))
}

function drawStats(frame: Frame, area: Rect, shown: number, time: number) {
  const cells = split(area, "columns", [-1, -1, -1, -1], 3)
  const total = source.total
  const load = loadOf(shown / total)
  const top = order.find((app) => !app.group)
  const share = top ? Math.round((valueOf(top.name, time) / source.used(time)) * 100) : 0
  const stats: [string, [string, Hex][]][] = [
    ["USED", [[shown.toFixed(1), FG], [` GB of ${totalLabel()}`, MUTED]]],
    ["FREE", [[Math.max(0, total - shown).toFixed(1), FG], [" GB", MUTED]]],
    ["LOAD", [[load, LOAD_COLOR[load]], [` ${Math.round((shown / total) * 100)}%`, MUTED]]],
    ["TOP APP", [[top?.name ?? "", FG], [` ${share}% of used`, MUTED]]],
  ]
  stats.forEach(([label, parts], index) => {
    const cell = cells[index]
    if (!cell) {
      return
    }
    if (index > 0) {
      put(frame, cell.x - 2, cell.y, "│", RULE)
      put(frame, cell.x - 2, cell.y + 1, "│", RULE)
    }
    put(frame, cell.x, cell.y, label, MUTED)
    let x = cell.x
    for (const [value, color] of parts) {
      x = text(frame, x, cell.y + 1, value, { fg: color, bg: BG }, cell)
    }
  })
}

/** The machine's memory as one bar of apps, with sub-cell edges, then the free part. */
function drawStack(frame: Frame, area: Rect) {
  const [label, bar, marks] = split(area, "rows", [1, 2, 1])
  if (!label || !bar || !marks) {
    return
  }
  put(frame, label.x, label.y, "IN USE, BY APP", MUTED)
  putRight(frame, label.x + label.columns, label.y, `${totalLabel()} GB`, MUTED)

  // Each segment's end, in columns.
  const ends: number[] = []
  const colors: Hex[] = []
  let at = 0
  for (const app of order) {
    at += (Math.max(0, values.get(app.name)?.value ?? 0) / source.total) * bar.columns
    ends.push(at)
    colors.push(mix(app.color, YELLOW, heat.get(app.name)?.value ?? 0))
  }
  const colorAt = (position: number) => {
    for (let index = 0; index < ends.length; index++) {
      if (position < (ends[index] ?? 0)) {
        return colors[index] ?? FREE
      }
    }
    return FREE
  }
  for (let column = 0; column < bar.columns; column++) {
    const left = colorAt(column)
    const right = colorAt(column + 0.999)
    let glyph = " "
    if (left !== right) {
      // The first edge inside this cell, in eighths.
      let edge = 1
      for (const end of ends) {
        if (end > column && end < column + 1) {
          edge = end - column
          break
        }
      }
      glyph = EIGHTHS[Math.round(edge * 8)] ?? " "
    }
    for (let row = 0; row < bar.rows; row++) {
      if (glyph === " " || glyph === "") {
        const dotted = left === FREE && row === bar.rows - 1 && column % 2 === 0
        put(frame, bar.x + column, bar.y + row, dotted ? "." : " ", DIM, left)
      } else {
        put(frame, bar.x + column, bar.y + row, glyph, left, right)
      }
    }
  }

  const mark = (fraction: number, name: string, color: Hex) => {
    const x = bar.x + Math.round(fraction * bar.columns) - 1
    put(frame, x - widthOf(name) - 1, marks.y, name, MUTED)
    put(frame, x, marks.y, "▲", color)
  }
  mark(HIGH, "high", YELLOW)
  mark(CRIT, "crit", RED)
}

function sparkline(frame: Frame, x: number, y: number, columns: number, name: string, time: number, color: Hex, bg: Hex) {
  const step = SPARK_SPAN / columns
  const base = Math.floor(time / step) * step
  const samples: number[] = []
  let low = Number.POSITIVE_INFINITY
  let high = Number.NEGATIVE_INFINITY
  for (let column = 0; column < columns; column++) {
    const value = valueOf(name, base - (columns - 1 - column) * step)
    samples.push(value)
    low = Math.min(low, value)
    high = Math.max(high, value)
  }
  const range = Math.max(high - low, 0.004)
  let line = ""
  for (const value of samples) {
    line += SPARK[Math.min(SPARK.length - 1, Math.floor(((value - low) / range) * SPARK.length))]
  }
  put(frame, x, y, line, color, bg)
}

function drawApps(frame: Frame, box: Rect, time: number, shown: number) {
  const inner = drawBox(frame.cells, box, {
    border: "single",
    style: frame.styles.style({ fg: BORDER, bg: BG }),
    title: "APPS BY MEMORY",
    titleStyle: frame.styles.style({ fg: MUTED, bg: BG }),
  })
  const area = inset(inner, [1, 1])
  if (area.rows < 4 || area.columns < 30) {
    return
  }
  const end = area.x + area.columns
  const nameX = area.x + 3
  const deltaX = end - 6
  const sparkColumns = area.columns >= 64 ? Math.min(14, Math.round(area.columns * 0.15)) : 0
  const sparkX = deltaX - 3 - sparkColumns
  const shareEnd = sparkColumns > 0 ? sparkX - 3 : deltaX - 3
  const usedEnd = shareEnd - 6
  const barEnd = usedEnd - 10

  put(frame, nameX, area.y, "APP", MUTED)
  putRight(frame, usedEnd, area.y, "USED", MUTED)
  putRight(frame, shareEnd, area.y, "SHARE", MUTED)
  if (sparkColumns > 0) {
    put(frame, sparkX, area.y, `LAST ${SPARK_SPAN} S`, MUTED)
  }
  put(frame, deltaX, area.y, "Δ", MUTED)
  rule(frame, area.x, area.y + 1, area.columns)

  const count = order.length
  const { footer } = listLayout(area.rows)
  const listY = area.y + 2
  const listRows = Math.max(1, Math.min(count, listLayout(area.rows).room))
  const at = order.findIndex((app) => app.name === selected)
  const list: Rect = { x: area.x, y: listY, columns: area.columns, rows: listRows }

  const baseNameColumns = 15
  let scale = 1
  let longestName = baseNameColumns
  for (const app of order) {
    scale = Math.max(scale, values.get(app.name)?.value ?? 0)
    longestName = Math.max(longestName, widthOf(app.name))
  }
  scale *= 1.08
  const nameAndBarColumns = barEnd - nameX
  const nameLimit = Math.max(baseNameColumns, Math.floor((nameAndBarColumns * 2) / 3))
  const nameColumns = Math.min(longestName, nameLimit, nameAndBarColumns)
  const barX = nameX + nameColumns + 1
  const barColumns = barEnd - barX
  const selectedY = Math.round(selectionRow.update(frame))
  if (selectedY >= 0 && selectedY < listRows) {
    paint(frame, { x: area.x, y: listY + selectedY, columns: area.columns, rows: 1 }, { bg: SELECTED })
    put(frame, area.x, listY + selectedY, "▎", YELLOW, SELECTED)
  }

  order.forEach((app, position) => {
    const row = Math.round(rows.get(app.name)?.update(frame) ?? position)
    if (row < 0 || row >= listRows) {
      return
    }
    const y = listY + row
    const bg = row === selectedY ? SELECTED : BG
    const value = Math.max(0, values.get(app.name)?.value ?? 0)
    const delta = deltaOf(app.name, time)
    const warm = heat.get(app.name)?.value ?? 0

    put(frame, area.x + 1, y, "■", app.color, bg)
    text(frame, nameX, y, truncate(app.name, nameColumns), { fg: app.group ? MUTED : FG, bg, bold: app.name === selected }, list)

    if (barColumns > 2) {
      const filled = Math.max(0, Math.min(barColumns, (value / scale) * barColumns))
      const whole = Math.floor(filled)
      const half = filled - whole >= 0.5 ? "╴" : ""
      put(frame, barX, y, "─".repeat(barColumns), RULE, bg)
      put(frame, barX, y, "─".repeat(whole) + half, app.group ? DIM : mix(app.color, YELLOW, warm), bg)
    }
    putRight(frame, usedEnd, y, `${gb(value)} GB`, warm > 0.5 ? mix(FG, YELLOW, warm) : FG, bg)
    putRight(frame, shareEnd, y, `${Math.round((value / Math.max(0.01, shown)) * 100)}%`, MUTED, bg)
    if (app.group) {
      return
    }
    if (sparkColumns > 0) {
      sparkline(frame, sparkX, y, sparkColumns, app.name, time, warm > 0.1 ? mix(DIM, YELLOW, warm) : DIM, bg)
    }
    if (Math.abs(delta) >= 0.1) {
      put(frame, deltaX, y, `${delta > 0 ? "▲" : "▼"} ${signed(delta)}`, delta > 0 ? YELLOW : GREEN, bg)
    } else {
      put(frame, deltaX + 1, y, "·", DIM, bg)
    }
  })

  const app = order[at]
  if (footer === 0 || !app) {
    return
  }
  const fy = listY + listRows
  rule(frame, area.x, fy, area.columns)
  const value = valueOf(app.name, time)
  const share = Math.round((value / source.used(time)) * 100)
  const x = put(frame, area.x, fy + 1, "INSPECT", MUTED)
  const nameEnd = put(frame, x + 3, fy + 1, app.name, FG)
  const summary =
    app.processes > 0
      ? `${app.processes} ${app.processes === 1 ? "process" : "processes"} · ${gb(value)} GB · ${share}% of used`
      : `${gb(value)} GB · ${share}% of used · not held by any one process`
  text(frame, nameEnd + 3, fy + 1, summary, { fg: MUTED, bg: BG }, area)
  if (footer < 5) {
    return
  }
  if (app.processes > 0) {
    const largest = largestOf(app.name, time)
    const concentrated = largest / value > 0.45 && app.processes > 1
    put(frame, area.x, fy + 3, "LARGEST", MUTED)
    put(
      frame,
      area.x + 10,
      fy + 3,
      app.processes > 1 ? `one process holds ${gb(largest)} GB` : `a single process · ${gb(largest)} GB`,
      concentrated ? YELLOW : FG,
    )
  }
  put(frame, area.x, fy + 4, "TREND", MUTED)
  const trend = source.trend(app.name, time)
  if (trend && Math.abs(trend.amount) >= 0.05) {
    const up = trend.amount > 0
    put(
      frame,
      area.x + 10,
      fy + 4,
      `${up ? "growing" : "shrinking"} · ${signed(trend.amount)} GB in ${trend.seconds.toFixed(1)} s`,
      up ? YELLOW : GREEN,
    )
  } else {
    put(frame, area.x + 10, fy + 4, `steady · ${signed(deltaOf(app.name, time), 2)} GB in ${SPARK_SPAN} s`, MUTED)
  }
}

function drawChart(frame: Frame, plot: Rect, time: number) {
  paint(frame, plot, { bg: PLOT })
  const total = source.total
  const low = total * FLOOR
  const units = plot.rows * 2
  const levelOf = (value: number) => ((value - low) / (total - low)) * units
  const step = CHART_SPAN / plot.columns
  const base = Math.floor(time / step) * step
  const shown = Math.round(reveal.update(frame) * plot.columns)
  const threshold = Math.floor(levelOf(HIGH * total) / 2)

  for (let column = 0; column < plot.columns; column++) {
    const x = plot.x + column
    const age = plot.columns - 1 - column
    const value = source.used(base - age * step)
    const color = value >= HIGH * total ? YELLOW : GREEN
    const visible = age < shown
    const top = visible ? Math.max(1, Math.min(units, Math.floor(levelOf(value)))) : 0
    for (let up = 0; up < plot.rows; up++) {
      const y = plot.y + plot.rows - 1 - up
      const lower = 2 * up
      const upper = lower + 1
      const state = (unit: number) => (unit < top - 1 ? "fill" : unit === top - 1 ? "line" : "empty")
      const below = state(lower)
      const above = state(upper)
      if (above === "fill") {
        put(frame, x, y, " ", FG, FILL)
      } else if (above === "line") {
        put(frame, x, y, "▀", color, FILL)
      } else if (below === "line") {
        put(frame, x, y, "▄", color, PLOT)
      } else if (below === "fill") {
        put(frame, x, y, "▄", FILL, PLOT)
      } else if (up === threshold) {
        put(frame, x, y, column % 2 === 0 ? "╌" : " ", DIM, PLOT)
      }
    }
  }
}

function drawTotal(frame: Frame, box: Rect, time: number) {
  const inner = drawBox(frame.cells, box, {
    border: "single",
    style: frame.styles.style({ fg: BORDER, bg: BG }),
    title: `TOTAL MEMORY · LAST ${CHART_SPAN} S`,
    titleStyle: frame.styles.style({ fg: MUTED, bg: BG }),
  })
  const area = inset(inner, [1, 1])
  if (area.rows < 6 || area.columns < 16) {
    return
  }
  const eventRows = Math.max(3, Math.floor(area.rows * 0.3))
  const [chartArea, axis, , divider, log] = split(area, "rows", [-1, 1, 1, 1, eventRows])
  if (!chartArea || !axis || !divider || !log) {
    return
  }
  const plot: Rect = { x: chartArea.x + 4, y: chartArea.y, columns: chartArea.columns - 4, rows: chartArea.rows }
  drawChart(frame, plot, time)
  for (const fraction of [1, 2 / 3, 1 / 3]) {
    const y = plot.y + Math.min(plot.rows - 1, Math.floor(((1 - fraction) / (1 - FLOOR)) * plot.rows))
    putRight(frame, chartArea.x + 2, y, String(Math.round(source.total * fraction)), MUTED)
  }
  put(frame, plot.x, axis.y, `-${CHART_SPAN} s`, MUTED)
  putRight(frame, plot.x + plot.columns, axis.y, "now", MUTED)
  rule(frame, area.x, divider.y, area.columns)

  put(frame, log.x, log.y, "EVENTS", MUTED)
  const room = log.rows - 1
  const recent = events.slice(-room)
  if (recent.length === 0) {
    put(frame, log.x, log.y + 1, "all quiet", DIM)
  }
  recent.forEach((event, row) => {
    const y = log.y + 1 + row
    const age = (frame.time - event.born) / 1000
    const fresh = Math.max(0, 1 - age / 1.2)
    const x = put(frame, log.x, y, clock(event.wall), MUTED)
    put(frame, x + 1, y, event.icon, event.color)
    const line = event.line()
    const typed = line.slice(0, Math.max(1, Math.floor(age * 70)))
    text(frame, x + 3, y, typed, { fg: mix(FG, "#ffffff", fresh), bg: BG, bold: fresh > 0.3 }, log)
  })
}

function drawFooter(frame: Frame, area: Rect, time: number) {
  const hints = source.live
    ? [["↑↓", "select"], ["q", "quit"]]
    : [["↑↓", "select"], ["r", "replay"], ["q", "quit"]]
  let x = area.x
  for (const [keys, label] of hints) {
    x = put(frame, x, area.y, keys ?? "", MUTED)
    x = put(frame, x + 1, area.y, label ?? "", MUTED) + 4
  }
  putRight(frame, area.x + area.columns, area.y, clock(startedWall + time * 1000), MUTED)
}

function view(frame: Frame) {
  if (started < 0) {
    started = frame.time
    startedWall = Date.now()
    reveal.to(1)
  }
  const time = (frame.time - started) / 1000
  source.tick(time)
  track(time, frame.time)

  paint(frame, frame.rect, { bg: BG })
  const page = inset(frame.rect, [1, 3])
  // Below 34 rows the gaps between sections go first.
  const gap = page.rows >= 34 ? 1 : 0
  const [header, line, , stats, , stack, , panels, , footer] = split(page, "rows", [
    1,
    1,
    gap,
    2,
    gap,
    4,
    gap,
    -1,
    gap,
    1,
  ])
  if (!header || !line || !stats || !stack || !panels || !footer) {
    return
  }
  // The apps panel's border and padding take two rows above the list and two below.
  order = rank(time, listLayout(panels.rows - 4).room)
  if (!order.some((app) => app.name === selected)) {
    selected = order[0]?.name ?? ""
  }
  order.forEach((app, position) => {
    // A row that's new starts where it belongs; one that changes rank slides there.
    const row = keyed(rows, app.name, () => createSpring(position, { stiffness: 260, damping: 26 }))
    row.to(position)
    if (app.name === selected) {
      if (time === 0) {
        selectionRow.set(position)
      } else {
        selectionRow.to(position)
      }
    }
    const value = keyed(values, app.name, () => createSpring(0, { stiffness: 150, damping: 17 }))
    // The bars come in one after another when the replay starts.
    value.to(time * 1000 > position * 55 ? valueOf(app.name, time) : 0)
    value.update(frame)
    const warm = keyed(heat, app.name, () => createTransition(0, { duration: 500, easing: easeOut }))
    warm.to(!app.group && deltaOf(app.name, time) > HOT ? 1 : 0)
    warm.update(frame)
  })
  used.to(source.used(time))
  const shown = Math.max(0, used.update(frame))

  drawHeader(frame, header, time)
  rule(frame, line.x, line.y, line.columns)
  drawStats(frame, stats, shown, time)
  drawStack(frame, stack)
  if (panels.columns >= 110) {
    const [left, right] = split(panels, "columns", [-16, -9], 3)
    if (left && right) {
      drawApps(frame, left, time, shown)
      drawTotal(frame, right, time)
    }
  } else {
    drawApps(frame, panels, time, shown)
  }
  drawFooter(frame, footer, time)
}

function keys(key: Key) {
  if (matchesShortcut(key, "q") || matchesShortcut(key, "escape")) {
    process.exit(0)
  }
  if (matchesShortcut(key, "r") && !source.live) {
    replay()
    return true
  }
  const move =
    key.name === "up" || matchesShortcut(key, "k") ? -1 : key.name === "down" || matchesShortcut(key, "j") ? 1 : 0
  if (move !== 0 && order.length > 0) {
    const at = order.findIndex((app) => app.name === selected)
    selected = order[(at + move + order.length) % order.length]?.name ?? selected
    return true
  }
  return false
}

const HELP = `ram: an animated memory dashboard

Usage: ram [--demo]

Shows this machine's memory, sampled from ps every second.

  --demo      replay a scripted scenario on an 18 GB machine instead
  -h, --help  show this help
`

if (import.meta.main) {
  const args = process.argv.slice(2)
  if (args.includes("-h") || args.includes("--help")) {
    process.stdout.write(HELP)
    process.exit(0)
  }
  const unknown = args.find((arg) => arg !== "--demo")
  if (unknown) {
    process.stderr.write(`ram: unknown option ${unknown}\n\n${HELP}`)
    process.exit(2)
  }
  if (!args.includes("--demo")) {
    try {
      use(createLive())
    } catch (error) {
      process.stderr.write(`ram: can't read memory with ps: ${error instanceof Error ? error.message : String(error)}\n`)
      process.exit(1)
    }
  }
  runApp({ fps: 30, view, keys })
}

export { keys, replay, use, view }

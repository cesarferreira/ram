// The machine's own memory: `ps` for what each app holds, and the kernel for what is in use. It
// samples once a second without blocking the screen, and keeps the last 30 s.

import { execFile, execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { freemem, hostname, platform, totalmem } from "node:os"
import { type AppInfo, type Hex, OTHER, PALETTE, type Source, SYSTEM } from "./source.ts"

const GB = 1024 * 1024 * 1024
const EVERY = 1
const KEEP = 30
const PS = ["-A", "-o", "rss=,comm="]

/** What one app's processes hold together, in bytes. */
interface Holding {
  bytes: number
  processes: number
  largest: number
}

interface Sample {
  time: number
  used: number
  values: Map<string, number>
  largest: Map<string, number>
}

/**
 * The app a command belongs to: on macOS the outermost `.app` bundle in its path, so Chrome's
 * helpers count as Chrome; otherwise the executable's name.
 */
function appOf(command: string) {
  const bundle = command.indexOf(".app/")
  const path = bundle >= 0 ? command.slice(0, bundle) : command.endsWith(".app") ? command.slice(0, -4) : command
  const name = path.slice(path.lastIndexOf("/") + 1).trim()
  return name || command.trim()
}

/** `ps -A -o rss=,comm=` output, grouped by app. RSS is in KB; processes holding none are left out. */
function parsePs(output: string) {
  const apps = new Map<string, Holding>()
  for (const line of output.split("\n")) {
    const match = /^\s*(\d+)\s+(.+?)\s*$/.exec(line)
    if (!match) {
      continue
    }
    const bytes = Number(match[1]) * 1024
    if (bytes <= 0) {
      continue
    }
    const name = appOf(match[2] ?? "")
    const app = apps.get(name) ?? { bytes: 0, processes: 0, largest: 0 }
    app.bytes += bytes
    app.processes += 1
    app.largest = Math.max(app.largest, bytes)
    apps.set(name, app)
  }
  return apps
}

/**
 * Bytes in use from `vm_stat`, the way Activity Monitor counts them: app memory (anonymous pages
 * that can't be purged), wired memory, and what the compressor holds.
 */
function parseVmStat(output: string) {
  const page = Number(/page size of (\d+) bytes/.exec(output)?.[1] ?? 4096)
  const pages = (label: string) => Number(new RegExp(`${label}:\\s+(\\d+)`).exec(output)?.[1] ?? Number.NaN)
  const anonymous = pages("Anonymous pages")
  const app = Number.isNaN(anonymous) ? pages("Pages active") : anonymous - (pages("Pages purgeable") || 0)
  const used = app + pages("Pages wired down") + (pages("Pages occupied by compressor") || 0)
  return Number.isNaN(used) ? null : used * page
}

/** Bytes in use from `/proc/meminfo`: everything the kernel can't hand out without swapping. */
function parseMeminfo(text: string) {
  const field = (name: string) => Number(new RegExp(`^${name}:\\s+(\\d+) kB`, "m").exec(text)?.[1] ?? Number.NaN)
  const used = field("MemTotal") - field("MemAvailable")
  return Number.isNaN(used) ? null : used * 1024
}

/**
 * One sample: every app, largest first, and what no process holds as "system". The dashboard
 * folds the apps that don't fit on the screen into "other".
 */
function sampleOf(time: number, used: number, apps: Map<string, Holding>) {
  const ranked = [...apps.entries()].sort((left, right) => right[1].bytes - left[1].bytes)
  const values = new Map<string, number>()
  const largest = new Map<string, number>()
  const processes = new Map<string, number>()
  let held = 0
  for (const [name, app] of ranked) {
    held += app.bytes
    values.set(name, app.bytes / GB)
    largest.set(name, app.largest / GB)
    processes.set(name, app.processes)
  }
  // Shared pages count once per process in RSS, so the apps can add up to more than is in use.
  values.set("system", Math.max(0, used - held) / GB)
  largest.set("system", 0)
  processes.set("system", 0)
  const sample: Sample = { time, used: used / GB, values, largest }
  return { sample, listed: ranked.map(([name]) => name), processes }
}

/** Reads used memory now, from whatever this system offers. */
function usedBytes(done: (bytes: number) => void) {
  const fallback = totalmem() - freemem()
  if (platform() === "linux") {
    try {
      done(parseMeminfo(readFileSync("/proc/meminfo", "utf8")) ?? fallback)
    } catch {
      done(fallback)
    }
    return
  }
  if (platform() === "darwin") {
    execFile("vm_stat", [], { encoding: "utf8" }, (error, stdout) => {
      done(error ? fallback : (parseVmStat(stdout) ?? fallback))
    })
    return
  }
  done(fallback)
}

function createLive(): Source {
  const total = totalmem() / GB
  const samples: Sample[] = []
  const colors = new Map<string, Hex>()
  let rows: AppInfo[] = []
  let busy = false
  let last = 0

  const colorOf = (name: string) => {
    let color = colors.get(name)
    if (!color) {
      color = PALETTE[colors.size % PALETTE.length] ?? OTHER
      colors.set(name, color)
    }
    return color
  }

  const record = (time: number, used: number, apps: Map<string, Holding>) => {
    const next = sampleOf(time, used, apps)
    samples.push(next.sample)
    while (samples.length > 2 && (samples[1]?.time ?? 0) < time - KEEP) {
      samples.shift()
    }
    rows = next.listed.map(
      (name): AppInfo => ({ name, color: colorOf(name), processes: next.processes.get(name) ?? 0, group: false }),
    )
    rows.push({ name: "system", color: SYSTEM, processes: 0, group: true })
  }

  /** A value at `time`, between the samples around it; the first or last outside them. */
  const at = (time: number, read: (sample: Sample) => number) => {
    const first = samples[0]
    if (!first) {
      return 0
    }
    if (time <= first.time) {
      return read(first)
    }
    for (let index = samples.length - 1; index >= 0; index--) {
      const before = samples[index]
      if (before && before.time <= time) {
        const after = samples[index + 1]
        if (!after) {
          return read(before)
        }
        const progress = (time - before.time) / Math.max(0.001, after.time - before.time)
        return read(before) + (read(after) - read(before)) * progress
      }
    }
    return read(first)
  }

  // The first sample is read before the first frame, so the screen never starts empty.
  record(0, totalmem() - freemem(), parsePs(execFileSync("ps", PS, { encoding: "utf8" })))
  usedBytes((bytes) => {
    const first = samples[0]
    if (first) {
      first.values.set("system", Math.max(0, bytes / GB - (first.used - (first.values.get("system") ?? 0))))
      first.used = bytes / GB
    }
  })

  const source: Source = {
    live: true,
    machine: hostname().replace(/\.local$/, "").toLowerCase(),
    total,
    apps: () => rows,
    value: (name, time) => at(time, (sample) => sample.values.get(name) ?? 0),
    used: (time) => at(time, (sample) => sample.used),
    largest: (name, time) => at(time, (sample) => sample.largest.get(name) ?? 0),
    trend: (name, time) => {
      const amount = source.value(name, time) - source.value(name, time - 4)
      return Math.abs(amount) >= 0.05 ? { amount, seconds: 4 } : null
    },
    tick: (time) => {
      if (busy || time - last < EVERY) {
        return
      }
      busy = true
      last = time
      execFile("ps", PS, { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 }, (error, stdout) => {
        if (error) {
          busy = false
          return
        }
        const apps = parsePs(stdout)
        usedBytes((bytes) => {
          record(time, bytes, apps)
          busy = false
        })
      })
    },
  }
  return source
}

export { appOf, createLive, parseMeminfo, parsePs, parseVmStat, sampleOf }

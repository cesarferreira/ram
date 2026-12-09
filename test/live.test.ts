import assert from "node:assert/strict"
import { test } from "node:test"
import { appOf, parseMeminfo, parsePs, parseVmStat, sampleOf } from "../live.ts"

const GB = 1024 * 1024 * 1024

test("helpers inside a macOS bundle count as the app", () => {
  assert.equal(
    appOf(
      "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/131/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)",
    ),
    "Google Chrome",
  )
  assert.equal(appOf("/Applications/Slack.app"), "Slack")
  assert.equal(appOf("/usr/sbin/WindowServer"), "WindowServer")
  assert.equal(appOf("kernel_task"), "kernel_task")
  assert.equal(appOf("node"), "node")
})

test("ps output is grouped by app, skipping processes that hold nothing", () => {
  const apps = parsePs(
    [
      "  1048576 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
      "  2097152 /Applications/Google Chrome.app/Contents/Frameworks/X.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)",
      "   524288 /usr/local/bin/node",
      "        0 kthreadd",
      "garbage",
    ].join("\n"),
  )
  assert.deepEqual(apps.get("Google Chrome"), { bytes: 3 * GB, processes: 2, largest: 2 * GB })
  assert.equal(apps.get("node")?.bytes, 0.5 * GB)
  assert.equal(apps.has("kthreadd"), false)
})

test("used memory comes from vm_stat the way Activity Monitor counts it", () => {
  const output = `Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                               12000.
Pages active:                            400000.
Pages inactive:                          390000.
Pages purgeable:                          10000.
Pages wired down:                        150000.
Pages occupied by compressor:             50000.
Anonymous pages:                         410000.
`
  assert.equal(parseVmStat(output), (410000 - 10000 + 150000 + 50000) * 16384)
  assert.equal(parseVmStat("nothing here"), null)
})

test("used memory comes from MemAvailable on Linux", () => {
  const text = "MemTotal:       32000000 kB\nMemFree:         2000000 kB\nMemAvailable:   16000000 kB\n"
  assert.equal(parseMeminfo(text), 16000000 * 1024)
})

test("a sample lists every app, largest first, and leaves the remainder to system", () => {
  const apps = new Map<string, { bytes: number; processes: number; largest: number }>()
  for (let index = 0; index < 12; index++) {
    apps.set(`app${index}`, { bytes: (12 - index) * 0.1 * GB, processes: 1, largest: (12 - index) * 0.1 * GB })
  }
  const { sample, listed, processes } = sampleOf(3, 10 * GB, apps)
  assert.equal(listed.length, 12)
  assert.equal(listed[0], "app0")
  assert.equal(processes.get("app11"), 1)
  assert.ok(Math.abs((sample.values.get("system") ?? 0) - (10 - 7.8)) < 1e-9)
  // Shared pages can make the apps add up to more than is in use: system never goes negative.
  assert.equal(sampleOf(3, 1 * GB, apps).sample.values.get("system"), 0)
})

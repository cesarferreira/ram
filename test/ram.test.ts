import assert from "node:assert/strict"
import { test } from "node:test"
import { createTestApp } from "tui"
import { keys, replay, view } from "../ram.ts"
import { APPS, HIGH, loadOf, TOTAL, usedAt } from "../sim.ts"

function run(ms: number, app: ReturnType<typeof createTestApp>) {
  for (let at = 0; at < ms; at += 33) {
    app.advance(33)
  }
  return app.screen().join("\n")
}

test("the scenario starts nominal and Chrome's spike makes the load high", () => {
  assert.equal(loadOf(usedAt(0) / TOTAL), "nominal")
  assert.equal(loadOf(usedAt(7) / TOTAL), "high")
  assert.ok(usedAt(7) / TOTAL > HIGH)
  assert.equal(APPS.length, 12)
})

test("the dashboard shows the spike, its events and the selected app", () => {
  replay()
  const app = createTestApp({ columns: 130, rows: 40, fps: 30, view, keys })
  const screen = run(7300, app)
  assert.match(screen, /● HIGH/)
  assert.match(screen, /16\.4 GB of 18/)
  assert.match(screen, /high 91%/)
  assert.match(screen, /▲ \+2\.3/)
  assert.match(screen, /▲ Google Chrome \+2\.3 GB/)
  assert.match(screen, /● load nominal → high/)
  assert.match(screen, /INSPECT {3}Google Chrome {3}24 processes/)
  assert.match(screen, /growing · \+2\.3 GB in 1\.4 s/)

  app.press("down")
  assert.match(run(500, app), /INSPECT {3}Docker Desktop {3}9 processes/)

  app.press("r")
  const replayed = run(1000, app)
  assert.match(replayed, /all quiet/)
  assert.match(replayed, /● NOMINAL/)
})

test("a small terminal drops the chart and folds the apps that don't fit into other", () => {
  replay()
  const app = createTestApp({ columns: 80, rows: 24, fps: 30, view, keys })
  const screen = run(2000, app)
  assert.match(screen, /APPS BY MEMORY/)
  assert.doesNotMatch(screen, /TOTAL MEMORY/)
  assert.match(screen, /Cursor/)
  assert.doesNotMatch(screen, /Spotify/)
  // Everything below Cursor, plus the scenario's own "other", is folded into one row.
  assert.match(screen, /■ other\s+─+\s+5\.3\d GB/)
  assert.match(screen, /INSPECT {3}\S/)
})

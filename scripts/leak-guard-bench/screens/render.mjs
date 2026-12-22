// Draws every screen with the Chrome that is on this computer and writes down
// where each secret stands: node screens/render.mjs <out folder>
import { existsSync } from 'node:fs'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { chromium } from 'playwright-core'

import { makeKit } from './kit.mjs'
import { screens as tuning } from './tuning.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const repo = resolve(here, '..', '..', '..')
const out = resolve(process.argv[2] ?? 'shots')
const MONO =
  "ui-monospace,Menlo,'Cascadia Mono',Consolas,'JetBrainsMono Nerd Font','Liberation Mono',monospace"

const kit = makeKit(282)
const { all, load } = tuning(kit)
const sets = {
  tuning: all,
  load: load.map((screen) => ({
    ...screen,
    situation: 'load',
    listed: false,
    theme: 'dark',
    px: 14
  }))
}
if (existsSync(join(here, 'held-out.mjs'))) {
  const heldOut = await import('./held-out.mjs')
  sets['held-out'] = heldOut.screens(makeKit(9001))
}
// Pages of our own code, as they are: nobody wrote them for this test.
const pages = JSON.parse(await readFile(join(here, 'real-pages.json'), 'utf8'))
sets['our-code'] = await Promise.all(
  pages.map(async ({ file, line }, index) => {
    const lines = (await readFile(join(repo, file), 'utf8'))
      .split(/\r?\n/)
      .slice(line - 1, line + 47)
    const dark = index % 3 !== 0
    const html = `<!doctype html><meta charset="utf-8"><style>*{margin:0}body{background:${dark ? '#1e1e1e' : '#fff'};color:${dark ? '#d4d4d4' : '#222'};font:14px/1.5 ${MONO};padding:20px;white-space:pre}</style>${lines.map((l) => `<div>${kit.esc(l) || ' '}</div>`).join('')}`
    return {
      name: `${String(index).padStart(2, '0')}-${file.replace(/[^a-z0-9]+/gi, '-').slice(-50)}`,
      situation: 'our own code',
      listed: false,
      theme: dark ? 'dark' : 'light',
      px: 14,
      scale: 1,
      width: 1920,
      height: 1080,
      html
    }
  })
)

const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROME ? { executablePath: process.env.CHROME } : { channel: 'chrome' })
})
const jobs = Object.entries(sets).flatMap(([set, list]) =>
  list.map((screen) => ({ set, ...screen }))
)
const drawn = Array.from({ length: jobs.length })
let next = 0
async function draw() {
  while (next < jobs.length) {
    const index = next++
    const { set, html, ...screen } = jobs[index]
    const { width, height, scale } = screen
    const context = await browser.newContext({
      viewport: { width: Math.round(width / scale), height: Math.round(height / scale) },
      deviceScaleFactor: scale
    })
    const page = await context.newPage()
    await page.setContent(html)
    await page.addStyleTag({ content: 'b[data-k]{font-weight:inherit}' })
    // One rect a line, cut to what shows on the screen.
    const secrets = await page.evaluate((s) => {
      const parts = (el) => {
        const found = []
        const walk = document.createTreeWalker(el, NodeFilter.SHOW_TEXT)
        for (let node = walk.nextNode(); node; node = walk.nextNode()) {
          for (let i = 0; i < node.data.length; i++) {
            if (/\s/.test(node.data[i])) continue
            const range = document.createRange()
            range.setStart(node, i)
            range.setEnd(node, i + 1)
            const r = range.getBoundingClientRect()
            let [l, t, q, b] = [r.left, r.top, r.right, r.bottom]
            for (let box = el.parentElement; box; box = box.parentElement) {
              if (getComputedStyle(box).overflow === 'visible') continue
              const c = box.getBoundingClientRect()
              ;[l, t, q, b] = [
                Math.max(l, c.left),
                Math.max(t, c.top),
                Math.min(q, c.right),
                Math.min(b, c.bottom)
              ]
            }
            ;[l, t, q, b] = [
              Math.max(l, 0),
              Math.max(t, 0),
              Math.min(q, innerWidth),
              Math.min(b, innerHeight)
            ]
            if (q - l < 1 || b - t < 1) continue
            // The same line: level with the last letter, and next to it on
            // either side (right-to-left text runs the other way).
            const last = found.at(-1)
            const level =
              last &&
              Math.min(b, last.b) - Math.max(t, last.t) > 0.5 * Math.min(b - t, last.b - last.t)
            if (level && l - last.q < 40 && last.l - q < 40) {
              ;[last.l, last.t, last.q, last.b] = [
                Math.min(last.l, l),
                Math.min(last.t, t),
                Math.max(last.q, q),
                Math.max(last.b, b)
              ]
              last.n += 1
            } else found.push({ l, t, q, b, n: 1 })
          }
        }
        return found.map((p) => ({
          rect: { x: p.l * s, y: p.t * s, w: (p.q - p.l) * s, h: (p.b - p.t) * s },
          letters: p.n
        }))
      }
      return [...document.querySelectorAll('b[data-k]')]
        .map((el) => ({ kind: el.dataset.k, parts: parts(el) }))
        .filter((x) => x.parts.length)
    }, scale)
    await mkdir(join(out, set), { recursive: true })
    await page.screenshot({ path: join(out, set, `${screen.name}.png`) })
    if (secrets.length) {
      // The same screen without the secrets' letters: what differs is their
      // ink, whatever is behind them. The judge needs no guess.
      await page.addStyleTag({
        content:
          'b[data-k],b[data-k] *{color:transparent!important;-webkit-text-fill-color:transparent!important;text-shadow:none!important;text-decoration-color:transparent!important}'
      })
      await page.screenshot({ path: join(out, set, `${screen.name}.bare.png`) })
    }
    await context.close()
    drawn[index] = { set, ...screen, secrets }
  }
}
await Promise.all(Array.from({ length: 4 }, draw))
await browser.close()
const scored = drawn.filter((screen) => screen.set !== 'load')
await writeFile(join(out, 'screens.json'), JSON.stringify(scored))
for (const set of Object.keys(sets)) {
  const of = scored.filter((screen) => screen.set === set)
  if (of.length)
    console.log(
      `${set}: ${of.length} screens, ${of.reduce((n, screen) => n + screen.secrets.length, 0)} secrets`
    )
}

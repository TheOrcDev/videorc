import assert from 'node:assert/strict'
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { delimiter, join } from 'node:path'
import { describe, it } from 'node:test'

import { labOnlyProblem, labPkexecProblem, onPath } from './linux-headless-lab-guard.mjs'

function sandbox() {
  const base = mkdtempSync(join(tmpdir(), 'lab-only-test-'))
  const lab = join(base, 'lab')
  const runtime = join(lab, 'runtime')
  mkdirSync(runtime, { recursive: true })
  const exe = (dir, name = 'pkexec') => {
    mkdirSync(dir, { recursive: true })
    const path = join(dir, name)
    writeFileSync(path, '#!/bin/sh\nexit 126\n')
    chmodSync(path, 0o755)
    return path
  }
  const labEnv = (extra = {}) => ({
    LAB_DIR: lab,
    XDG_RUNTIME_DIR: runtime,
    SWAYSOCK: join(runtime, 'sway-ipc.1000.42.sock'),
    ...extra
  })
  return {
    base,
    lab,
    runtime,
    exe,
    labEnv,
    done: () => rmSync(base, { recursive: true, force: true })
  }
}

describe('lab-only', () => {
  it('refuses a host desktop: Hyprland on /run/user/1000, no LAB_DIR', () => {
    const host = {
      XDG_RUNTIME_DIR: '/run/user/1000',
      WAYLAND_DISPLAY: 'wayland-1',
      HYPRLAND_INSTANCE_SIGNATURE: 'abc',
      SWAYSOCK: '/run/user/1000/sway-ipc.1000.1234.sock',
      PATH: '/usr/bin'
    }
    assert.match(labOnlyProblem(host), /LAB_DIR is not set/)
    assert.match(labPkexecProblem(host), /LAB_DIR is not set/)
  })

  it('refuses a LAB_DIR whose runtime or Sway socket is the host’s', () => {
    const t = sandbox()
    try {
      assert.match(
        labOnlyProblem(t.labEnv({ XDG_RUNTIME_DIR: '/run/user/1000' })),
        /XDG_RUNTIME_DIR \(\/run\/user\/1000\) is not inside the lab/
      )
      assert.match(
        labOnlyProblem(t.labEnv({ SWAYSOCK: '/run/user/1000/sway-ipc.1000.1.sock' })),
        /SWAYSOCK .* is not inside the lab/
      )
      assert.match(labOnlyProblem(t.labEnv({ LAB_DIR: 'relative/lab' })), /LAB_DIR is not set/)
    } finally {
      t.done()
    }
  })

  it('accepts the lab’s own environment', () => {
    const t = sandbox()
    try {
      assert.equal(labOnlyProblem(t.labEnv()), null)
      assert.equal(labOnlyProblem(t.labEnv({ SWAYSOCK: undefined })), null)
    } finally {
      t.done()
    }
  })

  it('refuses the real pkexec, or none, even in the lab', () => {
    const t = sandbox()
    try {
      const system = t.exe(join(t.base, 'usr', 'bin'))
      const env = t.labEnv({ PATH: join(t.base, 'usr', 'bin') })
      assert.equal(onPath('pkexec', env), system)
      assert.match(
        labPkexecProblem(env, { home: join(t.base, 'home') }),
        /is not the lab stand-in: it would ask polkit for root/
      )
      assert.match(
        labPkexecProblem(t.labEnv({ PATH: join(t.base, 'empty') }), { home: t.base }),
        /no pkexec on PATH/
      )
    } finally {
      t.done()
    }
  })

  it('accepts the stand-in in LAB_DIR, in ~/videorc-lab/lab-tools, or named by env', () => {
    const t = sandbox()
    try {
      const home = join(t.base, 'home')
      const system = join(t.base, 'usr', 'bin')
      t.exe(system)
      const inLab = join(t.lab, 'bin')
      t.exe(inLab)
      assert.equal(
        labPkexecProblem(t.labEnv({ PATH: [inLab, system].join(delimiter) }), { home }),
        null
      )
      const tools = join(home, 'videorc-lab', 'lab-tools')
      t.exe(tools)
      assert.equal(
        labPkexecProblem(t.labEnv({ PATH: [tools, system].join(delimiter) }), { home }),
        null
      )
      const elsewhere = t.exe(join(t.base, 'standin'))
      assert.equal(
        labPkexecProblem(
          t.labEnv({
            PATH: [join(t.base, 'standin'), system].join(delimiter),
            VIDEORC_LAB_PKEXEC_STANDIN: elsewhere
          }),
          { home }
        ),
        null
      )
      // The stand-in second on PATH: the real one would run.
      assert.match(
        labPkexecProblem(t.labEnv({ PATH: [system, inLab].join(delimiter) }), { home }),
        /not the lab stand-in/
      )
    } finally {
      t.done()
    }
  })
})

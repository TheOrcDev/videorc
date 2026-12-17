// @vitest-environment happy-dom
import { act, createElement } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { renderToStaticMarkup } from 'react-dom/server'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { gainReset } from '@/components/audio/gain-faders'
import { TooltipProvider } from '@/components/ui/tooltip'
import { createFrameEmitter } from '@/lib/audio/frame-source'
import type { MeterFrame } from '@/lib/audio/types'
import { defaultCaptureConfig } from '@/lib/capture'
import { applySyncChange } from '@/lib/microphone-sync-change'
import type { MeterInput } from '@/lib/mic-meter-input'
import {
  systemAudioRowView,
  systemAudioSwitchView,
  type SystemAudioSwitchInput
} from '@/lib/system-audio'
import {
  keepMicrophoneReadyHint,
  MicrophoneChannel,
  noiseReductionSwitchView,
  SoundsSettings,
  SyncCalibrationView,
  syncOffsetTag,
  SystemAudioSettings
} from './sources-audio-mixer'

const noop = (): void => {}

const NO_READING: MeterInput = { kind: 'value', peakDb: Number.NaN }

function render(
  input: Partial<SystemAudioSwitchInput>,
  {
    macOS = true,
    echoGuard = true,
    meter = NO_READING,
    open = false
  }: { macOS?: boolean; echoGuard?: boolean; meter?: MeterInput; open?: boolean } = {}
): string {
  const switchInput = {
    device: { status: 'available' as const },
    requested: false,
    sessionActive: false,
    audioBusActive: false,
    confirmed: null,
    joining: false,
    issue: null,
    ...input
  }
  const view = systemAudioRowView(systemAudioSwitchView(switchInput), switchInput.requested)
  return renderToStaticMarkup(
    createElement(
      TooltipProvider,
      null,
      createElement(SystemAudioSettings, {
        view,
        gainDb: -6,
        macOS,
        echoGuard,
        meter,
        sessionActive: input.sessionActive ?? false,
        defaultMoreOpen: open,
        onEnabledChange: noop,
        onGainChange: noop,
        onEchoGuardChange: noop,
        onOpenPermissions: noop,
        onResume: noop
      })
    )
  )
}

describe('Sources System audio row (plans 069, 173)', () => {
  it('is one row: the switch in the header and one line on what it captures', () => {
    const markup = render({})
    expect(markup).toContain('data-slot="source-item"')
    expect(markup).toContain('data-videorc-system-audio-settings=""')
    expect(markup).toContain('>System audio<')
    expect(markup).toMatch(/<span[^>]*role="switch"[^>]*aria-label="System audio"/)
    expect(markup).toContain('Everything your Mac plays, except Videorc.')
    // Plan 173, D4: the long explanation is folded into More.
    expect(markup).not.toContain('browser tab')
  })

  it('shows its level and the Level fader only while On', () => {
    const off = render({})
    expect(off).not.toContain('aria-label="System audio gain"')
    expect(off).not.toContain('Level shows while you record, go live, or keep Clips on.')
    const on = render({ requested: true })
    expect(on).toContain('aria-label="System audio gain"')
    expect(on).toContain('>−6.0 dB<')
    expect(on).toContain('aria-valuetext="−6.0 dB"')
  })

  it('says when the level moves instead of drawing a dead meter (plan 173)', () => {
    const idle = render({ requested: true })
    expect(idle).toContain('Level shows while you record, go live, or keep Clips on.')
    expect(idle).not.toContain('data-videorc-system-audio-visualizer')
    expect(idle).not.toContain('aria-label="System audio level"')
    expect(idle).not.toContain('data-slot="lcd-display"')
  })

  it('draws the meter once the bus level drives it', () => {
    const source = createFrameEmitter<MeterFrame>()
    const markup = render(
      { requested: true, sessionActive: true, audioBusActive: true, confirmed: true },
      { meter: { kind: 'source', source } }
    )
    expect(markup).toContain('data-videorc-system-audio-visualizer=""')
    expect(markup).toContain('aria-label="System audio level"')
    expect(markup).toMatch(/data-videorc-system-audio-visualizer=""[^]*data-slot="level-meter"/)
    expect(markup).not.toContain('data-slot="lcd-display"')
    expect(markup).not.toContain('Level shows while you record, go live, or keep Clips on.')
  })

  it('draws the idle Clips meter without a recording or livestream', () => {
    const source = createFrameEmitter<MeterFrame>()
    const markup = render(
      { requested: true, sessionActive: false, audioBusActive: true, confirmed: true },
      { meter: { kind: 'source', source } }
    )
    expect(markup).toContain('data-videorc-system-audio-visualizer=""')
    expect(markup).toContain('aria-label="System audio level"')
    expect(markup).not.toContain('Level shows while you record, go live, or keep Clips on.')
  })

  it('opens More to the echo guard and the three facts', () => {
    const markup = render({}, { open: true })
    expect(markup).toContain('Pause if your stream echoes back')
    expect(markup).toContain(
      'Your own stream open in a browser tab is captured too. Mute that tab: headphones don&#x27;t stop it.'
    )
    expect(markup).toContain(
      'Use headphones so your microphone doesn&#x27;t pick up your speakers.'
    )
    expect(markup).toContain(
      'Your Mac&#x27;s volume and mute don&#x27;t change what&#x27;s recorded.'
    )
  })

  it('states the Mac volume fact only on macOS', () => {
    expect(render({}, { macOS: false, open: true })).not.toContain('volume and mute')
  })

  it('keeps Windows copy free of Mac and Screen Recording wording', () => {
    const idle = render({}, { macOS: false, open: true })
    expect(idle).toContain('Everything your computer plays, except Videorc.')
    expect(idle).not.toContain('Mac')
    expect(idle).not.toContain('Screen Recording')
    const failed = render(
      {
        requested: true,
        sessionActive: true,
        audioBusActive: true,
        confirmed: false,
        issue: 'unavailable'
      },
      { macOS: false }
    )
    expect(failed).toContain('System audio couldn&#x27;t start.')
    expect(failed).not.toContain('Open Permissions')
    const bypassed = render(
      {
        requested: true,
        sessionActive: true,
        audioBusActive: true,
        confirmed: false,
        issue: 'bypassed'
      },
      { macOS: false }
    )
    expect(bypassed).toContain(
      'System audio is off until you stop, because the microphone is on a fallback input.'
    )
  })

  it('has the echo guard On by default, and it can be turned off (plan 076)', () => {
    const guard = /<span[^>]*role="switch"[^>]*>/
    const echoRow = (markup: string): string =>
      markup.slice(markup.indexOf('data-videorc-echo-guard'))
    expect(echoRow(render({}, { open: true })).match(guard)?.[0]).toContain('aria-checked="true"')
    expect(echoRow(render({}, { open: true, echoGuard: false })).match(guard)?.[0]).toContain(
      'aria-checked="false"'
    )
  })

  it('makes the echo guard a labelled settings row (plan 174 C-38)', () => {
    const row = render({}, { open: true })
    const echo = row.slice(row.indexOf('data-videorc-echo-guard'))
    expect(echo).toMatch(/data-slot="field-label"[^>]*>Pause if your stream echoes back</)
    expect(echo).toMatch(
      /data-slot="field-description"[^>]*>Stops System audio when your own stream/
    )
    expect(echo).toMatch(/<span[^>]*role="switch"/)
  })

  it('is only the row while off without Screen Recording permission', () => {
    const markup = render({ device: { status: 'permission-required' } })
    expect(markup).not.toContain('Needs permission')
    expect(markup).not.toContain('Turn it on above')
    expect(markup).not.toContain('Open Permissions')
    expect(markup).not.toContain('aria-label="System audio gain"')
    const onSwitch = markup.match(/<span[^>]*aria-label="System audio"[^>]*>/)?.[0]
    expect(onSwitch).toContain('aria-checked="false"')
    expect(onSwitch).not.toContain('aria-disabled="true"')
    expect(markup).not.toMatch(/<section(?=[^>]*data-slot="source-item")[^>]*data-disabled="true"/)
  })

  it('says one reason when turned on without Screen Recording permission', () => {
    const markup = render(
      { device: { status: 'permission-required' }, requested: true },
      { open: true }
    )
    // The page's Screen Recording alert has the fix; the row says why only.
    expect(markup).toContain('Uses the Screen Recording permission. Turn it on above.')
    expect(markup).not.toContain('Open Permissions')
    expect(markup).toContain('>Needs permission<')
    // Nothing to level or mix until the permission is there.
    expect(markup).not.toContain('aria-label="System audio gain"')
    expect(markup).not.toContain('Level shows while you record')
    const onSwitch = markup.match(/<span[^>]*aria-label="System audio"[^>]*>/)?.[0]
    expect(onSwitch).toContain('aria-checked="true"')
    expect(onSwitch).not.toContain('aria-disabled="true"')
    expect(markup).toMatch(/<section(?=[^>]*data-slot="source-item")[^>]*data-disabled="true"/)
    const echo = markup.slice(markup.indexOf('data-videorc-echo-guard'))
    expect(echo.match(/<span[^>]*role="switch"[^>]*>/)?.[0]).toContain('aria-disabled="true"')
  })

  it('makes an issue a warning Alert, with its action (plan 174 S3.8)', () => {
    const failed = render(
      {
        requested: true,
        sessionActive: true,
        audioBusActive: true,
        confirmed: false,
        issue: 'unavailable'
      },
      { macOS: true }
    )
    expect(failed).toMatch(/data-slot="alert"[^>]*data-variant="warning"/)
    expect(failed).toContain('>Open Permissions<')
  })

  it('keeps the On switch styled by its own state under the shortcut tooltip', () => {
    // The tooltip's trigger is a wrapper, so nothing it writes lands on the
    // Switch, whose track styles read its own data-checked/data-unchecked.
    const onSwitch = /<span[^>]*aria-label="System audio"[^>]*>/
    expect(render({ requested: true }).match(onSwitch)?.[0]).toContain('data-checked=""')
    expect(render({}).match(onSwitch)?.[0]).toContain('data-unchecked=""')
  })

  it('chips On outside a session, Receiving while mixed, and nothing while Off', () => {
    expect(render({ requested: true })).toContain('>On<')
    const source = createFrameEmitter<MeterFrame>()
    expect(
      render(
        { requested: true, sessionActive: true, audioBusActive: true, confirmed: true },
        { meter: { kind: 'source', source } }
      )
    ).toContain('>Receiving<')
    expect(render({})).not.toContain('data-slot="source-status"')
  })
})

function microphoneProps(): Parameters<typeof MicrophoneChannel>[0] {
  return {
    picker: createElement('div', { 'data-test-picker': '' }),
    microphoneSelected: true,
    status: null,
    meter: { kind: 'value', peakDb: -18 },
    monitorState: 'monitoring',
    unavailableReason: undefined,
    gainDb: 0,
    muted: false,
    syncOffsetMs: 0,
    syncUserSet: false,
    sessionActive: false,
    calibration: null,
    onGainChange: noop,
    onMutedChange: noop,
    onSyncChange: noop
  }
}

function renderMicrophone(
  overrides: Partial<Parameters<typeof MicrophoneChannel>[0]> = {}
): string {
  return renderToStaticMarkup(
    createElement(
      TooltipProvider,
      null,
      createElement(MicrophoneChannel, { ...microphoneProps(), ...overrides })
    )
  )
}

describe('Sources Microphone row (plans 093, 173)', () => {
  it('is one row: Mute in the header; picker, level and Gain in the body', () => {
    const markup = renderMicrophone()
    expect(markup).toContain('data-slot="source-item"')
    expect(markup).toContain('>Microphone<')
    expect(markup).toContain('data-videorc-mic-channel=""')
    expect(markup).toContain('data-videorc-mic-monitor-state="monitoring"')
    expect(markup).toMatch(/data-videorc-mic-preview=""[^]*aria-label="Microphone level"/)
    expect(markup).toMatch(/data-videorc-mic-preview=""[^]*data-slot="level-meter"/)
    expect(markup).not.toContain('data-slot="lcd-display"')
    expect(markup).toContain('data-slot="fader"')
    expect(markup).toContain('aria-label="Microphone gain"')
    expect(markup).toContain('>Gain<')
    expect(markup).toMatch(/<button[^>]*aria-label="Mute microphone"/)
    // Header first (Mute), then the body (picker, then the meter).
    const order = [
      'aria-label="Mute microphone"',
      'data-test-picker',
      'data-videorc-mic-preview'
    ].map((needle) => markup.indexOf(needle))
    expect([...order].sort((a, b) => a - b)).toEqual(order)
    // The device name lives in the picker only: no second "Monitoring" label.
    expect(markup).not.toContain('>Monitoring<')
  })

  it('shows the gain in dB with a typographic minus, and no number box', () => {
    expect(renderMicrophone({ gainDb: 0 })).toContain('>0.0 dB<')
    expect(renderMicrophone({ gainDb: 6 })).toContain('>+6.0 dB<')
    expect(renderMicrophone({ gainDb: -12 })).toContain('>−12.0 dB<')
    expect(renderMicrophone()).not.toMatch(/type="(number|text)"/)
  })

  it('makes the readout reset the gain once it is off its default (plan 174 C-38)', () => {
    const atDefault = renderMicrophone({ gainDb: 0 })
    expect(atDefault).toMatch(/<span[^>]*data-slot="source-control-value"[^>]*>0\.0 dB</)
    expect(atDefault).not.toContain('Reset to 0.0 dB')
    const raised = renderMicrophone({ gainDb: 6 })
    expect(raised).toMatch(/data-slot="source-control-value"[^>]*><button[^>]*>\+6\.0 dB/)
    expect(raised).toContain('<span class="sr-only">. Reset to 0.0 dB</span>')
  })

  it('resets to the default it is given, and offers nothing at the default', () => {
    const changes: number[] = []
    expect(gainReset(0, 0, (gainDb) => changes.push(gainDb))).toBeNull()
    const reset = gainReset(-12, -6, (gainDb) => changes.push(gainDb))
    expect(reset?.label).toBe('Reset to −6.0 dB')
    reset?.onReset()
    expect(changes).toEqual([-6])
  })

  it('presses the mute toggle and marks the row muted while muted', () => {
    const toggle = /<button[^>]*aria-label="Mute microphone"[^>]*>/
    expect(renderMicrophone({ muted: false }).match(toggle)?.[0]).toContain('aria-pressed="false"')
    const muted = renderMicrophone({
      muted: true,
      monitorState: 'muted',
      status: { label: 'Muted', tone: 'neutral' }
    })
    expect(muted.match(toggle)?.[0]).toContain('aria-pressed="true"')
    expect(muted).toMatch(
      /data-muted=""[^>]*data-slot="source-item"|data-slot="source-item"[^>]*data-muted=""/
    )
    expect(muted).toContain('data-videorc-mic-monitor-state="muted"')
    expect(muted).toContain('>Muted<')
  })

  it('says "No microphone selected" with none picked, and names a dead level honestly', () => {
    const none = renderMicrophone({ microphoneSelected: false, meter: NO_READING })
    expect(none).toContain('No microphone selected.')
    expect(none).toContain('data-videorc-mic-monitor-state="none"')
    const busy = renderMicrophone({ meter: NO_READING, unavailableReason: 'device-busy' })
    expect(busy).toContain('Another app is using this microphone.')
    expect(busy).toContain('data-videorc-mic-level-reason="device-busy"')
    expect(renderMicrophone()).not.toContain('data-videorc-mic-level-reason')
  })

  // Issue 1064: a running bus with no level paints nothing and says so; a
  // microphone the bus reads as digital silence is "Silent", not "Receiving".
  it("says the level is unavailable during a session, and Silent on the watchdog's word", () => {
    const unavailable = renderMicrophone({
      meter: NO_READING,
      monitorState: 'idle',
      sessionActive: true,
      sessionLevelUnavailable: true
    })
    expect(unavailable).toContain('data-videorc-mic-level-reason="session"')
    expect(unavailable).toContain(
      'Level unavailable. The meter shows only what your recording and stream hear.'
    )
    const silent = renderMicrophone({
      monitorState: 'silent',
      sessionActive: true,
      status: { label: 'Silent', tone: 'warn' }
    })
    expect(silent).toContain('data-videorc-mic-monitor-state="silent"')
    expect(silent).toContain('>Silent<')
    expect(silent).not.toContain('>Receiving<')
  })

  it('folds Sync into More, closed by default (plan 173, D2)', () => {
    const closed = renderMicrophone({ syncOffsetMs: 150, syncUserSet: true })
    expect(closed).not.toContain('data-slot="parameter-slider"')
    expect(closed).toContain('aria-label="More microphone settings"')
  })

  it('gives Sync a typed millisecond field, and says when a change waits for the next session', () => {
    const idle = renderMicrophone({ syncOffsetMs: 150, defaultMoreOpen: true })
    expect(idle).toContain('data-slot="parameter-slider"')
    expect(idle).toContain('>Microphone sync<')
    expect(idle).toContain('>ms<')
    expect(idle).toContain('value="150"')
    // Which way it moves, in words (plan 174 C-27).
    expect(idle).toContain('Moves your voice later (+) or earlier (−) to line up with the video.')
    expect(idle).not.toContain('Applies from the next recording or stream.')
    expect(renderMicrophone({ sessionActive: true, defaultMoreOpen: true })).toContain(
      'Applies from the next recording or stream.'
    )
  })

  it('tags the header while Sync is off its default, so a folded setting never surprises', () => {
    expect(renderMicrophone({ syncOffsetMs: 150, syncUserSet: true })).toContain('>Sync +150 ms<')
    expect(renderMicrophone({ syncOffsetMs: 0, syncUserSet: true })).not.toContain('Sync +')
  })

  it('keeps Keep microphone ready in More, as a labelled switch (plan 174 S3.6, D5)', () => {
    const markup = renderMicrophone({
      defaultMoreOpen: true,
      keepReady: {
        checked: true,
        description: keepMicrophoneReadyHint('darwin'),
        onCheckedChange: noop
      }
    })
    expect(markup).toContain('data-videorc-mic-keep-ready=""')
    expect(markup).toContain('>Keep microphone ready<')
    // A settings row: the Field's label names its switch once mounted.
    expect(markup).toMatch(
      /data-videorc-mic-keep-ready=""[^]*>Keep microphone ready<[^]*role="switch"[^>]*aria-checked="true"/
    )
    expect(markup).toContain('macOS shows its microphone indicator while it&#x27;s open')
    expect(renderMicrophone({ defaultMoreOpen: true })).not.toContain('Keep microphone ready')
  })

  it('shows Calibrate only when given (development builds, plan 173 D3)', () => {
    expect(renderMicrophone({ defaultMoreOpen: true })).not.toContain('Calibrate')
    expect(
      renderMicrophone({
        defaultMoreOpen: true,
        calibration: createElement('span', null, 'Calibrate')
      })
    ).toContain('Calibrate')
  })
})

describe('syncOffsetTag (plan 173)', () => {
  it('is null at the default, signed with a typographic minus otherwise', () => {
    expect(syncOffsetTag(150, true)).toBe('Sync +150 ms')
    expect(syncOffsetTag(-40, true)).toBe('Sync −40 ms')
    expect(syncOffsetTag(0, true)).toBeNull()
    expect(syncOffsetTag(150, false)).toBeNull()
  })
})

describe('microphone noise reduction switch (PR 1036)', () => {
  const noiseRow = (markup: string): string =>
    markup.slice(markup.indexOf('data-videorc-mic-noise-reduction'))
  const noiseSwitch = (markup: string): string =>
    noiseRow(markup).match(/<span[^>]*role="switch"[^>]*>/)?.[0] ?? ''

  it('is a labelled settings row in the body, right under Gain, never folded into More', () => {
    const markup = renderMicrophone()
    expect(markup).toContain('data-videorc-mic-noise-reduction=""')
    expect(noiseRow(markup)).toMatch(/data-slot="field-label"[^>]*>Noise reduction</)
    expect(noiseRow(markup)).toMatch(
      /data-slot="field-description"[^>]*>Cuts background noise while you record or go live\. The level shows the cleaned sound only then\.</
    )
    // One switch, not an Off/On pair.
    expect(noiseSwitch(markup)).toContain('data-size="sm"')
    expect(markup).not.toMatch(/>Off<\/button>|>On<\/button>/)
    expect(markup).not.toContain('>RNNoise<')
    // Below the Gain fader, and visible with More closed.
    expect(markup.indexOf('aria-label="Microphone gain"')).toBeLessThan(
      markup.indexOf('data-videorc-mic-noise-reduction')
    )
    expect(markup).not.toContain('data-slot="parameter-slider"')
  })

  it('is checked for rnnoise and unchecked for off', () => {
    expect(noiseSwitch(renderMicrophone())).toContain('aria-checked="false"')
    expect(noiseSwitch(renderMicrophone({ noiseSuppression: 'off' }))).toContain(
      'aria-checked="false"'
    )
    expect(noiseSwitch(renderMicrophone({ noiseSuppression: 'rnnoise' }))).toContain(
      'aria-checked="true"'
    )
  })

  it("can't turn On with no microphone, and says why", () => {
    const markup = renderMicrophone({ microphoneSelected: false })
    expect(noiseSwitch(markup)).toContain('aria-checked="false"')
    expect(noiseSwitch(markup)).toContain('aria-disabled="true"')
    expect(noiseRow(markup)).toContain(
      'Cuts background noise while you record or go live. Choose a microphone to turn it on.'
    )
  })

  it('keeps Off possible after the microphone is removed while On', () => {
    const markup = renderMicrophone({ noiseSuppression: 'rnnoise', microphoneSelected: false })
    expect(noiseSwitch(markup)).toContain('aria-checked="true"')
    expect(noiseSwitch(markup)).not.toContain('aria-disabled="true"')
    expect(noiseRow(markup)).not.toContain('Choose a microphone')
  })

  it('maps each state to checked, disabled and its line', () => {
    const level = 'The level shows the cleaned sound only then.'
    const reason = 'Choose a microphone to turn it on.'
    expect(noiseReductionSwitchView('off', true)).toMatchObject({ checked: false, disabled: false })
    expect(noiseReductionSwitchView('off', true).description).toContain(level)
    expect(noiseReductionSwitchView('rnnoise', true)).toMatchObject({
      checked: true,
      disabled: false
    })
    expect(noiseReductionSwitchView('off', false)).toMatchObject({ checked: false, disabled: true })
    expect(noiseReductionSwitchView('off', false).description).toContain(reason)
    expect(noiseReductionSwitchView('rnnoise', false)).toMatchObject({
      checked: true,
      disabled: false
    })
    expect(noiseReductionSwitchView('rnnoise', false).description).toContain(level)
  })
})

describe('microphone noise reduction switch, clicked (PR 1036)', () => {
  let container: HTMLDivElement
  let root: Root

  beforeEach(() => {
    vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
  })

  afterEach(async () => {
    await act(async () => root.unmount())
    container.remove()
    vi.unstubAllGlobals()
  })

  async function clickNoiseSwitch(
    overrides: Partial<Parameters<typeof MicrophoneChannel>[0]>
  ): Promise<ReturnType<typeof vi.fn>> {
    const onNoiseSuppressionChange = vi.fn()
    await act(async () => {
      root.render(
        createElement(
          TooltipProvider,
          null,
          createElement(MicrophoneChannel, {
            ...microphoneProps(),
            onNoiseSuppressionChange,
            ...overrides
          })
        )
      )
    })
    const control = container.querySelector<HTMLElement>(
      '[data-videorc-mic-noise-reduction] [role="switch"]'
    )
    if (!control) throw new Error('no Noise reduction switch')
    // The row's label names its switch.
    const labelledBy = control.getAttribute('aria-labelledby')
    expect(labelledBy && document.getElementById(labelledBy)?.textContent).toBe('Noise reduction')
    await act(async () => control.click())
    return onNoiseSuppressionChange
  }

  it('turns On to rnnoise and Off to off', async () => {
    expect(await clickNoiseSwitch({ noiseSuppression: 'off' })).toHaveBeenCalledWith('rnnoise')
    expect(await clickNoiseSwitch({ noiseSuppression: 'rnnoise' })).toHaveBeenCalledWith('off')
  })

  it('never turns On with no microphone, and always turns Off', async () => {
    expect(
      await clickNoiseSwitch({ noiseSuppression: 'off', microphoneSelected: false })
    ).not.toHaveBeenCalled()
    const off = await clickNoiseSwitch({ noiseSuppression: 'rnnoise', microphoneSelected: false })
    expect(off).toHaveBeenCalledTimes(1)
    expect(off).toHaveBeenCalledWith('off')
  })
})

describe('applySyncChange (plan 093)', () => {
  const audio = {
    ...defaultCaptureConfig.audio,
    microphoneSyncOffsetMs: 150,
    microphoneSyncOffsetUserSet: true
  }

  it('a drag, a keypress or a typed value is a manual trim', () => {
    for (const reason of ['drag', 'keyboard', 'input'] as const) {
      expect(applySyncChange({ ...audio, microphoneSyncOffsetUserSet: false }, 40, reason)).toEqual(
        {
          ...audio,
          microphoneSyncOffsetMs: 40,
          microphoneSyncOffsetUserSet: true
        }
      )
    }
  })

  it('clamps to the backend range and stores whole milliseconds', () => {
    expect(applySyncChange(audio, 5000, 'input').microphoneSyncOffsetMs).toBe(1000)
    expect(applySyncChange(audio, 12.6, 'drag').microphoneSyncOffsetMs).toBe(13)
  })

  it('a reset restores the structural default and clears the user-set flag', () => {
    expect(applySyncChange(audio, 0, 'reset')).toEqual({
      ...audio,
      microphoneSyncOffsetMs: 0,
      microphoneSyncOffsetUserSet: false
    })
  })
})

describe('Sync calibration (plan 093, D3)', () => {
  function renderCalibration(
    overrides: Partial<Parameters<typeof SyncCalibrationView>[0]> = {}
  ): string {
    return renderToStaticMarkup(
      createElement(SyncCalibrationView, {
        developer: false,
        status: 'unavailable',
        measuredLagLabel: 'Not measured yet',
        detail: 'Record a flash-and-click test first, then import its JSON.',
        canApply: false,
        onImport: async () => {},
        onApply: noop,
        ...overrides
      })
    )
  }

  it('is folded by default: only the Calibrate button shows', () => {
    const markup = renderCalibration()
    expect(markup).toContain('>Calibrate<')
    expect(markup).not.toContain('Import JSON')
  })

  it('opens to the measurement, Import JSON and Apply, without a second Reset', () => {
    const markup = renderCalibration({ defaultOpen: true })
    expect(markup).toContain('Not measured yet')
    expect(markup).toContain('Import JSON')
    expect(markup).toContain('>Apply<')
    expect(markup).not.toContain('>Reset<')
    expect(markup).toContain('Record a flash-and-click test first, then import its JSON.')
  })

  it('offers the pnpm stimulus only in development builds', () => {
    expect(renderCalibration({ defaultOpen: true })).not.toContain('Stimulus')
    expect(renderCalibration({ defaultOpen: true, developer: true })).toContain('Stimulus')
  })
})

describe('Sources Sounds row (plan 189 S7)', () => {
  const renderSounds = (props: Partial<Parameters<typeof SoundsSettings>[0]> = {}): string =>
    renderToStaticMarkup(
      createElement(
        TooltipProvider,
        null,
        createElement(SoundsSettings, {
          volumeDb: 0,
          monitor: true,
          meter: NO_READING,
          disabled: false,
          onVolumeChange: noop,
          onMonitorChange: noop,
          ...props
        })
      )
    )

  it('is one row: the Level fader, the meter line and Hear sounds yourself, on by default', () => {
    const markup = renderSounds()
    expect(markup).toContain('data-slot="source-item"')
    expect(markup).toContain('data-videorc-sounds-source-row=""')
    expect(markup).toContain('>Sounds<')
    expect(markup).toContain('aria-label="Sounds level"')
    expect(markup).toContain('>Level<')
    expect(markup).toContain('Hear sounds yourself')
    expect(markup).toContain('Use headphones, or your microphone may pick the sound up again.')
    expect(markup).toMatch(
      /role="switch"[^>]*aria-checked="true"|aria-checked="true"[^>]*role="switch"/
    )
    // No dead meter outside a session (plan 173).
    expect(markup).toContain('Level shows while recording or live.')
  })

  it('draws the meter once the bus mixes sounds, and resets Level off its default', () => {
    const source = createFrameEmitter<MeterFrame>()
    const markup = renderSounds({ meter: { kind: 'source', source }, volumeDb: -6 })
    expect(markup).toContain('data-videorc-sounds-visualizer=""')
    expect(markup).toMatch(/data-videorc-sounds-visualizer=""[^]*data-slot="level-meter"/)
    expect(markup).not.toContain('Level shows while recording or live.')
    expect(markup).toContain('Reset to 0.0 dB')
    expect(markup).toContain('−6.0 dB')
  })

  it('turns off with Hear sounds yourself off, and locks while Videorc reconnects', () => {
    expect(renderSounds({ monitor: false })).toMatch(
      /role="switch"[^>]*aria-checked="false"|aria-checked="false"[^>]*role="switch"/
    )
    const locked = renderSounds({ disabled: true, volumeDb: 3 })
    expect(locked).toContain('data-disabled="true"')
    expect(locked).not.toContain('Reset to 0.0 dB')
  })
})

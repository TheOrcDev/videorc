// Plan 267 P2: the talk-show stage on the phone remote, as pure functions
// over `state.room` (the Studio's `remote_room.rs`). app.js turns the keys
// into buttons; the desktop decides every refusal and says why.

// What each key reads. The layout names come from the desktop.
export const STAGE_COPY = {
  host: 'Host',
  onStage: 'On stage',
  backstage: 'Backstage',
  spotlight: 'Spotlight',
  tapToBringOn: 'Tap to bring on',
  tapToSend: 'Tap to send backstage · Hold to spotlight',
  tapToSendSpotlit: 'Tap to send backstage · Hold to clear',
  hostHint: 'Always on stage · Hold to spotlight',
  hostHintSpotlit: 'Always on stage · Hold to clear',
  holdToSpotlight: 'Hold to spotlight.',
  holdToClear: 'Hold to clear the spotlight.'
}

// Plan 267 P3: the keys a producer's phone may send. The desktop refuses
// every other kind before it is relayed (`PRODUCER_INTENT_KINDS` in
// remote_lan.rs; a script test holds the two lists equal). The page only
// hides what would be refused.
export const PRODUCER_INTENT_KINDS = [
  'roomLayout',
  'roomPersonOn',
  'roomPersonOff',
  'roomSpotlight',
  'sceneApply',
  'takeoverShow',
  'takeoverHide',
  'bannerShow',
  'bannerHide',
  'bannerToggle',
  'commentHighlight',
  'commentHighlightClear',
  'soundPlay',
  'soundStop',
  'screenHide',
  'clipMark'
]

// The role `ready` names: anything but `producer` is full control.
export function phoneRole(detail) {
  return detail?.role === 'producer' ? 'producer' : 'full'
}

export function roleAllows(role, kind) {
  return role !== 'producer' || PRODUCER_INTENT_KINDS.includes(kind)
}

// The Stage group's keys, or null while no talk show is open.
export function stageKeys(room) {
  if (!room || !Array.isArray(room.people)) return null
  const layouts = (room.layouts ?? []).map((layout) => ({
    id: layout.id,
    name: layout.label,
    on: room.layout === layout.id,
    disabled: !layout.enabled,
    hint: layout.enabled ? undefined : layout.reason,
    intent: { kind: 'roomLayout', layout: layout.id }
  }))
  const people = room.people.map((person) => {
    const blocked = !person.onStage && !person.host ? room.bringOnBlocked : undefined
    let hint
    if (person.host) hint = person.spotlight ? STAGE_COPY.hostHintSpotlit : STAGE_COPY.hostHint
    else if (!person.onStage) hint = blocked ?? STAGE_COPY.tapToBringOn
    else hint = person.spotlight ? STAGE_COPY.tapToSendSpotlit : STAGE_COPY.tapToSend
    return {
      identity: person.identity,
      name: person.spotlight ? `${person.name} · ${STAGE_COPY.spotlight}` : person.name,
      on: Boolean(person.onStage),
      hint,
      // The host is never sent backstage; a full stage takes no one more.
      disabled: Boolean(blocked),
      tap: person.host
        ? null
        : {
            kind: person.onStage ? 'roomPersonOff' : 'roomPersonOn',
            identity: person.identity
          },
      hold: person.onStage
        ? person.spotlight
          ? { kind: 'roomSpotlight' }
          : { kind: 'roomSpotlight', identity: person.identity }
        : null,
      // What a short tap on a hold-only key (the host) says.
      holdHint: person.spotlight ? STAGE_COPY.holdToClear : STAGE_COPY.holdToSpotlight
    }
  })
  return { layouts, people }
}

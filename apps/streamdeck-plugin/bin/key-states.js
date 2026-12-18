export function recordKeyLit(state) {
    return Boolean(state?.sessionActive && state.recordEnabled);
}
export function streamKeyLit(state) {
    return Boolean(state?.sessionActive && state.streamEnabled);
}
export function recordKeyIntent(state) {
    return { kind: recordKeyLit(state) ? 'recordStop' : 'recordStart' };
}
export function streamKeyIntent(state) {
    return { kind: streamKeyLit(state) ? 'streamStop' : 'streamStart' };
}
export function micKeyLit(state) {
    return state?.micMuted === false;
}
export function systemAudioKeyLit(state) {
    return Boolean(state?.systemAudioAvailable && state.systemAudioOn);
}
export function layoutKeyLit(state, layoutPreset) {
    return Boolean(layoutPreset) && state?.layoutPreset === layoutPreset;
}
export function takeoverKeyLit(state, assetId) {
    return Boolean(assetId) && state?.activeTakeoverId === assetId;
}
export function takeoverKeyIntent(state, assetId) {
    if (state?.activeTakeoverId && (!assetId || state.activeTakeoverId === assetId)) {
        return { kind: 'takeoverHide' };
    }
    return assetId ? { kind: 'takeoverShow', assetId } : null;
}
export function bannerKeyLit(describe, bannerId) {
    return Boolean(describe?.banners?.find((banner) => banner.id === bannerId)?.shown);
}
export function soundKeyLit(describe, soundId) {
    return Boolean(describe?.sounds?.find((sound) => sound.id === soundId)?.playing);
}
export function buddyKeyLit(state) {
    return state?.buddyLive === true;
}
export function buddyKeyIntent() {
    return { kind: 'buddyLiveToggle' };
}
/** Plan 263 R7: the Ring light key, lit while the light is on. */
export function ringLightKeyLit(state) {
    return state?.ringLight === true;
}
export function ringLightKeyIntent() {
    return { kind: 'ringLightToggle' };
}
const SCREEN_FIELDS = [
    ['presentingScreen', 'presentingScreenName'],
    ['monitorScreen', 'monitorScreenName']
];
/** Labels Videorc numbers by the screens' order, which can change after a
 * re-plug or a new main display: a screen with no name ("Screen 2"), and
 * twin monitors of one model and size ("DELL U2723QE 2 (2560 × 1440)").
 * The key never moves by them. */
function positionalName(name) {
    return /^Screen \d+$/.test(name) || / \d+ \([\d.]+ × [\d.]+\)$/.test(name);
}
/**
 * The key's settings with its screens found again by name, or null when
 * nothing changes. For each picked screen: while its saved id is connected,
 * the id stays and the key learns that screen's current name (a numbered
 * label only when none is saved). When the id is gone (macOS gives a
 * re-plugged monitor a new id), exactly one connected screen with the saved
 * name gets the key, unless that name is numbered by order. Otherwise the
 * key stays as it is and reads Pick screens. `screens`: describe's connected
 * screens (undefined until describe arrives, or from an app older than the key).
 */
export function streamManagerScreensRemembered(settings, screens) {
    if (!Array.isArray(screens) || screens.length === 0)
        return null;
    let next = null;
    for (const [idKey, nameKey] of SCREEN_FIELDS) {
        const id = settings[idKey];
        const name = settings[nameKey];
        const connected = id ? screens.find((screen) => screen.id === id) : undefined;
        let found;
        if (connected) {
            const learns = connected.name !== name && (!name || !positionalName(connected.name));
            if (learns)
                found = connected;
        }
        else if (name && !positionalName(name)) {
            const named = screens.filter((screen) => screen.name === name);
            if (named.length === 1)
                found = named[0];
        }
        if (!found)
            continue;
        next = { ...(next ?? settings), [idKey]: found.id, [nameKey]: found.name };
    }
    return next;
}
function shownOn(state, screenId) {
    const place = state?.streamManager;
    return Boolean(screenId && state?.windows?.comments && place?.visible && place.screenId === screenId);
}
/** On (state 1) while the window shows on the Presenting screen and Hide
 * from stream is off: viewers see it. */
export function streamManagerScreenKeyLit(state, settings) {
    return shownOn(state, settings.presentingScreen) && !state?.streamManager?.hiddenFromStream;
}
/** Null (the key alerts) until two different screens are picked. */
export function streamManagerScreenKeyIntent(settings) {
    const { presentingScreen, monitorScreen } = settings;
    if (!presentingScreen || !monitorScreen || presentingScreen === monitorScreen)
        return null;
    return { kind: 'streamManagerScreenSwap', presentingScreen, monitorScreen };
}
/** A hold: to the front where it is, or closed when it has the focus. */
export function streamManagerFrontOrCloseIntent() {
    return { kind: 'streamManagerFrontOrClose' };
}
export function streamManagerScreenKeyBlock(describe) {
    if (!describe)
        return null;
    if (!Array.isArray(describe.screens))
        return 'update';
    return describe.screenMoves === 'wayland' ? 'wayland' : null;
}
/** Whether a tap (`tap`) or a hold (`hold`) may send its intent: blocked
 * keys stay quiet on press, since the title already says why. */
export function streamManagerScreenKeyAllows(block, gesture) {
    if (block === 'update')
        return false;
    return !(block === 'wayland' && gesture === 'tap');
}
/** The property inspector's note for a blocked key, else null. */
export function streamManagerScreenKeyNotice(block) {
    if (block === 'update') {
        return 'This key needs a newer Videorc. Update Videorc, then pick your two screens here.';
    }
    if (block === 'wayland') {
        return ("Wayland doesn't let Videorc move windows, so a tap does nothing in this session. " +
            'Hold the key to bring the Stream Manager to the front, or to close it.');
    }
    return null;
}
/** `describe`: Videorc's describe, once it arrived; its `screens` are the
 * connected screens. */
export function streamManagerScreenKeyTitle(state, connected, settings, describe) {
    if (!connected)
        return 'Videorc\noffline';
    const block = streamManagerScreenKeyBlock(describe);
    if (block === 'update')
        return 'Update\nVideorc';
    if (block === 'wayland')
        return 'Not on\nWayland';
    const screens = describe?.screens;
    const picked = [settings.presentingScreen, settings.monitorScreen];
    const isConnected = (id) => Boolean(id) && (!screens || screens.some((screen) => screen.id === id));
    if (!picked.every(isConnected) || picked[0] === picked[1])
        return 'Pick\nscreens';
    if (shownOn(state, settings.presentingScreen)) {
        return state?.streamManager?.hiddenFromStream ? 'Hidden' : 'Present';
    }
    if (shownOn(state, settings.monitorScreen))
        return 'Monitor';
    const place = state?.streamManager;
    return state?.windows?.comments && place?.visible && place.screenId ? 'Away' : 'Closed';
}
/**
 * A key saved before scenes (a `layoutPreset` and no scene) still asks for
 * its layout: Videorc puts on the first scene that uses it (plan 231 D14). So
 * the key names that layout, as it reads in Videorc, never the scene on
 * stream. Two lines fit a key.
 */
const LEGACY_LAYOUT_KEY_TITLES = {
    'screen-camera': 'Screen +\ncamera',
    'screen-only': 'Screen\nonly',
    'camera-only': 'Camera\nonly',
    'side-by-side': 'Side by\nside',
    'vertical-camera-top': 'Camera\ntop',
    'vertical-camera-bottom': 'Camera\nbottom',
    'vertical-split': 'Split',
    'vertical-screen-camera': 'Screen +\ncamera',
    'vertical-screen-only': 'Screen\nonly',
    'vertical-camera-only': 'Camera\nonly'
};
/**
 * The Scene key's title: its scene's name (with ON while on stream) once one
 * is chosen; before that, an old key's layout, else "Scene".
 */
export function sceneActionTitle(state, settings, connected) {
    if (!connected)
        return 'Videorc\noffline';
    if (settings.sceneId) {
        const scene = state?.savedScenes?.find((entry) => entry.id === settings.sceneId);
        if (!scene)
            return 'Scene';
        return state?.activeSavedSceneId === scene.id ? `${scene.name}\nON` : scene.name;
    }
    return (settings.layoutPreset && LEGACY_LAYOUT_KEY_TITLES[settings.layoutPreset]) || 'Scene';
}
/** Both Scene actions read the ordered scene list. Old keys keep their wire request. */
export function sceneActionIntent(settings) {
    return settings.sceneId
        ? { kind: 'sceneApply', sceneId: settings.sceneId }
        : settings.layoutPreset
            ? { kind: 'sceneApply', layoutPreset: settings.layoutPreset }
            : null;
}
export function sceneActionOptions(state) {
    return (state?.savedScenes ?? []).map(({ id, name }) => ({ value: id, label: name }));
}

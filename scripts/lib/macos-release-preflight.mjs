// Notarization credentials that must come from the environment. APPLE_TEAM_ID
// is intentionally NOT here: the `dist:release` script bakes it inline
// (APPLE_TEAM_ID=C2PA37RB58 electron-builder …), so requiring it in the ambient
// env would falsely fail the documented `pnpm dist:desktop:release` path.
export const REQUIRED_RELEASE_ENV_VARS = ['APPLE_ID', 'APPLE_APP_SPECIFIC_PASSWORD']

// Plan 214 (P0a): the one Developer ID provisioning profile, for the app
// (base64 or a path), that lets the release embed the Videorc Camera
// extension. A release without it ships no camera and fails the artifact
// validator, so the preflight fails first and names it. The extension itself
// needs no profile; the retired VIDEORC_MACOS_PROFILE_CAMERA fails when set.
export const REQUIRED_CAMERA_PROFILE_ENV_VARS = ['VIDEORC_MACOS_PROFILE_APP']
export const RETIRED_CAMERA_PROFILE_ENV_VARS = ['VIDEORC_MACOS_PROFILE_CAMERA']

export const REQUIRED_RELEASE_TOOLS = [
  { id: 'codesign', label: 'codesign' },
  { id: 'spctl', label: 'spctl' },
  { id: 'notarytool', label: 'xcrun notarytool' },
  { id: 'stapler', label: 'xcrun stapler' }
]

export const REQUIRED_RELEASE_PATHS = [
  {
    id: 'macEntitlements',
    label: 'apps/desktop/build-resources/entitlements.mac.plist'
  },
  {
    id: 'macInheritEntitlements',
    label: 'apps/desktop/build-resources/entitlements.mac.inherit.plist'
  },
  {
    id: 'releaseOutputDir',
    label: 'apps/desktop/release'
  }
]

export function evaluateMacosReleasePreflight({
  platform = 'darwin',
  env = {},
  tools = {},
  paths = {},
  signing = {},
  bridgeVersionCheck
} = {}) {
  const checks = []

  checks.push({
    type: 'platform',
    label: 'macOS host',
    ok: platform === 'darwin',
    detail: platform === 'darwin' ? 'darwin' : `got ${platform}`
  })

  for (const name of REQUIRED_RELEASE_ENV_VARS) {
    const present = typeof env[name] === 'string' && env[name].trim().length > 0
    checks.push({
      type: 'env',
      label: name,
      ok: present,
      detail: present ? 'present' : 'missing'
    })
  }

  for (const name of REQUIRED_CAMERA_PROFILE_ENV_VARS) {
    const present = typeof env[name] === 'string' && env[name].trim().length > 0
    checks.push({
      type: 'env',
      label: name,
      ok: present,
      detail: present
        ? 'present'
        : 'missing: the Videorc Camera app provisioning profile (plan 214; see docs/releases/macos-signing.md)'
    })
  }

  for (const name of RETIRED_CAMERA_PROFILE_ENV_VARS) {
    const present = typeof env[name] === 'string' && env[name].trim().length > 0
    if (present) {
      checks.push({
        type: 'env',
        label: name,
        ok: false,
        detail:
          'set but no longer used: the extension embeds no profile (plan 214 P0a); remove it from the environment and ~/.videorc-release.env'
      })
    }
  }

  // Signing can come from either the keychain "Developer ID Application"
  // identity (the primary path — electron-builder auto-detects it) or an
  // exported CSC_LINK/CSC_KEY_PASSWORD certificate. Require at least one; never
  // echo the certificate value.
  const hasKeychainIdentity = signing.keychainIdentity === true
  const hasCscCertificate =
    typeof env.CSC_LINK === 'string' &&
    env.CSC_LINK.trim().length > 0 &&
    typeof env.CSC_KEY_PASSWORD === 'string' &&
    env.CSC_KEY_PASSWORD.trim().length > 0
  checks.push({
    type: 'signing',
    label: 'Developer ID Application',
    ok: hasKeychainIdentity || hasCscCertificate,
    detail: hasKeychainIdentity
      ? 'keychain identity'
      : hasCscCertificate
        ? 'CSC_LINK certificate'
        : 'no keychain identity and no CSC_LINK certificate'
  })

  for (const tool of REQUIRED_RELEASE_TOOLS) {
    checks.push({
      type: 'tool',
      label: tool.label,
      ok: tools[tool.id] === true,
      detail: tools[tool.id] === true ? 'available' : 'missing'
    })
  }

  for (const path of REQUIRED_RELEASE_PATHS) {
    checks.push({
      type: 'path',
      label: path.label,
      ok: paths[path.id] === true,
      detail: paths[path.id] === true ? 'ready' : 'missing or not writable'
    })
  }

  if (bridgeVersionCheck !== undefined) {
    checks.push({
      type: 'bridge-version',
      label: 'bridge version above live GPUI feed',
      ok: bridgeVersionCheck.ok === true,
      detail:
        bridgeVersionCheck.ok === true
          ? (bridgeVersionCheck.note ??
            `${bridgeVersionCheck.bridgeVersion} > live ${bridgeVersionCheck.liveGpuiVersion}`)
          : (bridgeVersionCheck.problems ?? ['failed']).join('; ')
    })
  }

  return {
    ok: checks.every((check) => check.ok),
    checks
  }
}

export function formatMacosReleasePreflightReport(result) {
  const status = result.ok ? 'PASS' : 'FAIL'
  const lines = [`macos-release-preflight: ${status}`]

  for (const check of result.checks) {
    const mark = check.ok ? 'ok' : 'missing'
    lines.push(`[${mark}] ${check.type}: ${check.label} (${check.detail})`)
  }

  return lines.join('\n')
}

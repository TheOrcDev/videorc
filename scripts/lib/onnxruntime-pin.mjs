// Plan 278 F3a: the ONNX Runtime the Linux package ships, as pure checks
// over `vendor/onnxruntime/pin.json` and the staged folder. The backend loads
// it only by its exact path (`ml_runtime.rs`) and refuses another 1.x minor,
// so the pin, the staged file name and the backend's `PINNED_VERSION` move
// together.

/** The release `ort` 2.0.0-rc.15 (API 1.31) is built against. */
export const ONNXRUNTIME_VERSION = '1.31.1'

/** The library the backend loads on Linux, and its folder in a package. */
export const LINUX_LIBRARY = `libonnxruntime.so.${ONNXRUNTIME_VERSION}`
export const LINUX_RESOURCES_DIR = 'resources/onnxruntime'

/** What the staged folder (and the package's `resources/onnxruntime/`) holds. */
export const LINUX_STAGED_FILES = Object.freeze([
  LINUX_LIBRARY,
  'LICENSE',
  'ThirdPartyNotices.txt',
  'SOURCE.txt'
])

const SHA256 = /^[0-9a-f]{64}$/

/** Why `pin` can't be used for Linux x64, or none. */
export function assessOnnxruntimePin(pin) {
  const problems = []
  if (pin?.version !== ONNXRUNTIME_VERSION) {
    problems.push(
      `version is ${JSON.stringify(pin?.version)}, expected ${ONNXRUNTIME_VERSION} (ml_runtime.rs PINNED_VERSION and ort's API)`
    )
  }
  const linux = pin?.['linux-x64']
  if (!linux) {
    problems.push('no linux-x64 entry')
    return { ok: false, problems }
  }
  const expectedUrl = `https://github.com/microsoft/onnxruntime/releases/download/v${ONNXRUNTIME_VERSION}/onnxruntime-linux-x64-${ONNXRUNTIME_VERSION}.tgz`
  if (linux.url !== expectedUrl) {
    problems.push(`linux-x64 url is not Microsoft's ${ONNXRUNTIME_VERSION} release: ${linux.url}`)
  }
  if (!SHA256.test(String(linux.sha256 ?? ''))) problems.push('linux-x64 sha256 is not a SHA-256')
  if (linux.root !== `onnxruntime-linux-x64-${ONNXRUNTIME_VERSION}`) {
    problems.push(`linux-x64 root is ${JSON.stringify(linux.root)}`)
  }
  if (linux.library !== `lib/${LINUX_LIBRARY}`) {
    problems.push(
      `linux-x64 library is ${JSON.stringify(linux.library)}, expected lib/${LINUX_LIBRARY}`
    )
  }
  return { ok: problems.length === 0, problems }
}

/** The `SOURCE.txt` staged beside the library. */
export function sourceText(pin) {
  const linux = pin['linux-x64']
  return [
    `ONNX Runtime ${pin.version} (Linux x64, CPU), Microsoft's release build, MIT licence.`,
    `Archive: ${linux.url}`,
    `Archive SHA-256: ${linux.sha256}`,
    `Source: https://github.com/microsoft/onnxruntime/tree/v${pin.version}`,
    ''
  ].join('\n')
}

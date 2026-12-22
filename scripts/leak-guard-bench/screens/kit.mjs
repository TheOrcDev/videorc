// What a screen is made with: seeded, so every run draws the same screens.
// Every secret is invented, and built from pieces so that nothing shaped like
// a key ever stands in the repository.
const UPPER = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'
const LOWER = UPPER.toLowerCase()
const DIGITS = '0123456789'
export const HEX = `${DIGITS}abcdef`
export const MIXED = UPPER + LOWER + DIGITS

export function makeKit(seed) {
  let state = seed >>> 0
  const rnd = () => {
    // mulberry32
    state = (state + 0x6d2b79f5) >>> 0
    let t = state
    t = Math.imul(t ^ (t >>> 15), t | 1)
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
  const pick = (chars, n) =>
    Array.from({ length: n }, () => chars[Math.floor(rnd() * chars.length)]).join('')
  const esc = (text) => text.replace(/&/g, '&amp;').replace(/</g, '&lt;')
  const values = {
    openai: () => ['sk', '-proj-', pick(MIXED, 48)].join(''),
    anthropic: () => ['sk', '-ant-', 'api03-', pick(`${MIXED}_-`, 60), 'AA'].join(''),
    stripe: () => ['sk', '_live_', pick(MIXED, 24)].join(''),
    github: () => ['gh', 'p_', pick(MIXED, 36)].join(''),
    aws_id: () => ['AK', 'IA', pick(`${UPPER}234567`, 16)].join(''),
    aws_secret: () => pick(`${MIXED}+/`, 40),
    google: () => ['AI', 'za', pick(`${MIXED}_-`, 35)].join(''),
    slack: () =>
      ['xo', 'xb-', pick(DIGITS, 12), '-', pick(DIGITS, 12), '-', pick(MIXED, 24)].join(''),
    npm: () => ['npm', '_', pick(MIXED, 36)].join(''),
    jwt: () =>
      ['ey', 'J', pick(MIXED, 33), '.ey', 'J', pick(MIXED, 60), '.', pick(`${MIXED}_-`, 43)].join(
        ''
      ),
    token: () => pick(MIXED, 32),
    hex: () => pick(HEX, 64),
    password: () => pick(LOWER, 5) + pick(UPPER, 1) + pick(DIGITS, 3) + '!' + pick(LOWER, 3),
    word: () => pick(LOWER, 8)
  }
  const secret = (kind, text = values[kind]()) => `<b data-k="${kind}">${esc(text)}</b>`
  return { rnd, pick, esc, secret, values }
}

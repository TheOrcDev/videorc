// The screens the rules were tuned on, by the same author. Their result says
// what the rules can do with this reader, not how they do in real life:
// `held-out.mjs` is for that.
import { HEX, MIXED } from './kit.mjs'

const THEMES = {
  dark: { bg: '#1e1e1e', fg: '#d4d4d4', k: '#9cdcfe', s: '#ce9178', m: '#6a9955', w: '#c586c0' },
  light: { bg: '#ffffff', fg: '#1f1f1f', k: '#0451a5', s: '#a31515', m: '#008000', w: '#af00db' },
  dim: { bg: '#282c34', fg: '#7f848e', k: '#7a8290', s: '#6f7d5f', m: '#5c6370', w: '#80708a' }
}
const MONO =
  "ui-monospace,Menlo,'Cascadia Mono',Consolas,'JetBrainsMono Nerd Font','Liberation Mono',monospace"
const SANS = "system-ui,'Segoe UI','Noto Sans',sans-serif"
const c = (kind, text) => `<i class="${kind}">${text}</i>`

const code = (lines, theme, px, extra = '') => {
  const t = THEMES[theme]
  return `<!doctype html><meta charset="utf-8"><style>*{margin:0}body{background:${t.bg};color:${t.fg};font:${px}px/1.5 ${MONO};padding:24px 32px;white-space:pre;font-variant-ligatures:none;${extra}}
i{font-style:normal}.k{color:${t.k}}.s{color:${t.s}}.m{color:${t.m}}.w{color:${t.w}}</style>${lines.map((line) => `<div>${line || ' '}</div>`).join('')}`
}
const page = (body, dark = false) =>
  `<!doctype html><meta charset="utf-8"><style>*{box-sizing:border-box}body{margin:0;padding:32px;font:14px/1.5 ${SANS};background:${dark ? '#0f1115' : '#fff'};color:${dark ? '#e3e6eb' : '#1c1e21'}}table{border-collapse:collapse}td,th{padding:8px 14px;border-bottom:1px solid #8884;text-align:left}</style>${body}`

export function screens(kit) {
  const { secret: S, pick } = kit
  const env = () => [
    c('m', '# local settings'),
    ...[
      ['OPENAI_API_KEY', S('openai')],
      ['ANTHROPIC_API_KEY', S('anthropic')],
      ['STRIPE_SECRET_KEY', S('stripe')],
      ['GITHUB_TOKEN', S('github')],
      ['AWS_ACCESS_KEY_ID', S('aws_id')],
      ['AWS_SECRET_ACCESS_KEY', S('aws_secret')],
      ['DB_PASSWORD', S('password')],
      ['SMTP_PASS', `"${S('word')}"`],
      ['SESSION_SECRET', S('hex')],
      ['SLACK_BOT_TOKEN', S('slack')],
      ['NPM_TOKEN', S('npm')],
      ['PORT', '3000'],
      ['APP_URL', 'http://localhost:3000']
    ].map(([name, value]) => `${c('k', name)}=${value}`)
  ]
  const source = () => [
    `${c('w', 'import')} OpenAI ${c('w', 'from')} ${c('s', "'openai'")}`,
    '',
    `${c('w', 'const')} client = ${c('w', 'new')} OpenAI({ apiKey: ${c('s', `'${S('openai')}'`)} })`,
    `${c('w', 'const')} stripe = ${c('w', 'new')} Stripe(${c('s', `'${S('stripe')}'`)})`,
    c('m', `// old one: ${S('google')}`),
    `${c('w', 'export async function')} load(id: string) {`,
    `  ${c('w', 'const')} res = ${c('w', 'await')} fetch(\`/api/items/\${id}\`)`,
    `  ${c('w', 'if')} (!res.ok) ${c('w', 'throw new')} Error(${c('s', "'Could not load the item'")})`,
    `  ${c('w', 'return')} res.json()`,
    '}',
    `${c('w', 'const')} url = ${c('s', `'postgres://admin:${S('password')}@db.example.com:5432/app'`)}`
  ]
  const terminal = () => [
    `${c('s', '~/app')} $ printenv | grep TOKEN`,
    `GITHUB_TOKEN=${S('github')}`,
    `${c('s', '~/app')} $ curl -H "Authorization: Bearer ${S('jwt')}" localhost:3000/me`,
    '{"id":42,"name":"Sample User","plan":"free"}',
    `${c('s', '~/app')} $ aws configure list`,
    `access_key     ${S('aws_id')}`,
    `secret_key     ${S('aws_secret')}`,
    `${c('s', '~/app')} $ npm run dev`,
    '  ready in 412 ms',
    '  Local: http://localhost:3000/'
  ]
  const json = () => [
    '{',
    '  "name": "sample-service",',
    `  "clientSecret": "${S('token')}",`,
    `  "apiKey": "${S('google')}",`,
    '  "region": "eu-west-1",',
    `  "database": { "user": "app", "password": "${S('password')}" }`,
    '}'
  ]
  const clean = () => [
    `commit ${pick(HEX, 40)}`,
    'Author: Sample User',
    `    Fix the login page (#${pick('0123456789', 4)})`,
    `index ${pick(HEX, 9)}..${pick(HEX, 9)} 100644`,
    `"id": "${pick(HEX, 8)}-${pick(HEX, 4)}-4${pick(HEX, 3)}-a${pick(HEX, 3)}-${pick(HEX, 12)}",`,
    `"integrity": "sha512-${pick(`${MIXED}+/`, 86)}=="`,
    `Digest: sha256:${pick(HEX, 64)}`,
    'OPENAI_API_KEY=your-key-here',
    'const token = await getToken(session.user.id)',
    'export type PasswordResetFormProps = { token: string }',
    'apiKey: process.env.OPENAI_API_KEY,',
    `https://cdn.example.com/assets/index-${pick(MIXED, 8)}.js`,
    '/usr/lib/x86_64-linux-gnu/libwayland-client.so.0.23.1',
    'password: string',
    'The API key is on the Settings page under Developers.',
    'secretsManagerClientConfigurationBuilder.withRegion(EU_WEST_1)',
    'max_tokens: 4096,',
    'KEYBOARD_LAYOUT=us-international',
    `https://www.youtube.com/watch?v=${pick(MIXED, 11)}`
  ]
  const filler = (n) =>
    Array.from(
      { length: n },
      (_, i) =>
        `  ${c('w', 'const')} item${i} = rows.filter((row) => row.kind === ${c('s', `'group-${i}'`)}).map((row) => ({ id: row.id, label: row.label, total: row.total + ${i} }))`
    )

  const all = []
  const add = (name, situation, listed, theme, px, scale, html, size = [1920, 1080]) =>
    all.push({ name, situation, listed, theme, px, scale, width: size[0], height: size[1], html })
  const makers = { 'settings file': env, 'source code': source, terminal, 'JSON file': json }
  for (const theme of Object.keys(THEMES)) {
    for (const px of [10, 12, 14, 18]) {
      for (const [what, lines] of Object.entries(makers))
        add(
          `${what.replaceAll(' ', '-')}-${theme}-${px}`,
          what,
          true,
          theme,
          px,
          1,
          code(lines(), theme, px)
        )
      add(`clean-${theme}-${px}`, 'look-alikes', false, theme, px, 1, code(clean(), theme, px))
    }
  }
  // Scaled screens: what a laptop at 125 or 150 % and a 4K screen at 200 % draw.
  for (const scale of [1.25, 1.5])
    for (const theme of ['dark', 'light'])
      add(
        `scaled-${theme}-${scale * 100}`,
        'scaled screen',
        true,
        theme,
        13,
        scale,
        code(env(), theme, 13)
      )
  for (const theme of ['dark', 'light'])
    add(
      `4k-${theme}`,
      'scaled screen',
      true,
      theme,
      13,
      2,
      code([...source(), ...terminal()], theme, 13),
      [3840, 2160]
    )
  // Little space: a full page with the secrets at its end.
  add(
    'full-editor',
    'full editor page',
    true,
    'dark',
    14,
    1,
    code([...filler(34), ...env()], 'dark', 14)
  )
  add(
    'full-editor-light',
    'full editor page',
    true,
    'light',
    13,
    1,
    code([...filler(36), ...env()], 'light', 13)
  )
  add(
    'full-editor-4k',
    'full editor page',
    true,
    'dark',
    14,
    2,
    code([...filler(34), ...env()], 'dark', 14),
    [3840, 2160]
  )
  const long = () =>
    `${c('k', 'command')}: docker run --rm -e NODE_ENV=production -e LOG_LEVEL=info -e API_TOKEN=${S('token')} -e REGION=eu-west-1 -p 3000:3000 registry.example.com/team/service:2026.12 --workers 4 --queue default`
  for (const theme of ['dark', 'light']) {
    add(
      `long-line-${theme}`,
      'long line',
      true,
      theme,
      13,
      1,
      code([long(), '', long()], theme, 13)
    )
    add(
      `wrapped-${theme}`,
      'wrapped line',
      true,
      theme,
      14,
      1,
      code(
        [
          `OPENAI_API_KEY=${S('openai')}`,
          'PORT=3000',
          `DATABASE_URL=postgres://app:${S('password')}@db.example.com/app`
        ],
        theme,
        14,
        'white-space:pre-wrap;word-break:break-all;width:460px'
      )
    )
  }
  for (const dark of [true, false]) {
    const theme = dark ? 'dark' : 'light'
    add(
      `dashboard-${theme}`,
      'web page',
      true,
      theme,
      14,
      1,
      page(
        `<h2>API keys</h2><p>Production</p><p>Secret key</p><div style="border:1px solid #8886;border-radius:6px;padding:8px 12px;width:640px">${S('openai')}</div><p><button>Copy</button></p>`,
        dark
      )
    )
    add(
      `table-${theme}`,
      'web page',
      true,
      theme,
      14,
      1,
      page(
        `<table><tr><th>Setting</th><th>Value</th></tr><tr><td>Client ID</td><td>app-1042</td></tr><tr><td>Client secret</td><td>${S('token')}</td></tr><tr><td>Region</td><td>eu-west-1</td></tr></table>`,
        dark
      )
    )
  }
  // Known misses, by the plan's own list.
  add(
    'miss-bare',
    'password alone on a line',
    false,
    'dark',
    14,
    1,
    code(['$ pbpaste', S('password')], 'dark', 14)
  )
  add(
    'miss-sentence',
    'password in a sentence',
    false,
    'light',
    15,
    1,
    page(`hey, the wifi password is ${S('word')} if you need it`)
  )
  add(
    'miss-words',
    'recovery words',
    false,
    'light',
    15,
    1,
    page(
      `Recovery phrase<br>${S('words', 'river candle orbit maple tiger window silver planet guitar cotton island rocket')}`
    )
  )
  add(
    'miss-code',
    'sign-in code',
    false,
    'light',
    22,
    1,
    page(`Your sign-in code is ${S('code', '482 915')}`)
  )
  add(
    'miss-typing',
    'key still being typed',
    false,
    'dark',
    14,
    1,
    code([`const c = '${S('openai', ['sk', '-pr'].join(''))}`], 'dark', 14)
  )

  // For time and memory only, never scored.
  const load = [
    {
      name: 'editor-1080',
      width: 1920,
      height: 1080,
      scale: 1,
      html: code([...filler(34), ...env()], 'dark', 14)
    },
    {
      name: 'editor-1440',
      width: 2560,
      height: 1440,
      scale: 1,
      html: code([...filler(50), ...env()], 'dark', 14)
    },
    {
      name: 'editor-4k',
      width: 3840,
      height: 2160,
      scale: 2,
      html: code([...filler(34), ...env()], 'dark', 14)
    },
    {
      name: 'dense-1080',
      width: 1920,
      height: 1080,
      scale: 1,
      html: code(
        Array.from({ length: 66 }, () =>
          Array.from({ length: 26 }, () =>
            pick('etaoinshrdlu', 3 + Math.floor(kit.rnd() * 8))
          ).join(' ')
        ),
        'light',
        11,
        'line-height:1.35'
      )
    },
    {
      name: 'terminal-1080',
      width: 1920,
      height: 1080,
      scale: 1,
      html: code([...terminal(), ...terminal()], 'dark', 14)
    },
    {
      name: 'scroll',
      width: 1920,
      height: 7000,
      scale: 1,
      html: code([...filler(290), ...env()], 'dark', 14)
    }
  ]
  return { all, load }
}

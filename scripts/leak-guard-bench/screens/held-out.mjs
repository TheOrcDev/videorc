// Held-out screen generator for plan 282 S0 (Leak guard reader benchmark).
// Deterministic given `kit` ({ rnd, pick, esc }). No network, no images,
// no literal key-shaped strings in source.

const LOWER = 'abcdefghijklmnopqrstuvwxyz'
const UPPER = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'
const DIG = '0123456789'
const HEX = '0123456789abcdef'
const ALNUM = LOWER + UPPER + DIG
const ALNUM_DASH = ALNUM + '_-'
const B64 = ALNUM + '+/'
const B64URL = ALNUM + '-_'
const PASS_EXTRA = '!@#$%^*()-_=+'
const TRICKY = '0O1lI' + ALNUM

const MONO = 'ui-monospace, "SF Mono", "Cascadia Mono", "Consolas", "Liberation Mono", monospace'
const MONO_ALT = '"Courier New", "DejaVu Sans Mono", ui-monospace, monospace'
const SANS = 'system-ui, -apple-system, "Segoe UI", "Helvetica Neue", Arial, sans-serif'
const SERIF = 'Georgia, "Times New Roman", serif'
const HAND = '"Brush Script MT", "Segoe Script", "Comic Sans MS", cursive'

const THEMES = {
  dark: {
    kind: 'dark',
    bg: '#111419',
    panel: '#181c24',
    chrome: '#0d1015',
    border: '#272d38',
    fg: '#e6ebf2',
    muted: '#8c96a8',
    accent: '#5aa9ff',
    green: '#6ad48b',
    yellow: '#e7c16b',
    red: '#f07178',
    codeBg: '#141820',
    rowAlt: '#161b23',
  },
  light: {
    kind: 'light',
    bg: '#ffffff',
    panel: '#f6f8fa',
    chrome: '#eceff4',
    border: '#d6dce5',
    fg: '#1a202c',
    muted: '#5c6778',
    accent: '#1d6ce0',
    green: '#16794b',
    yellow: '#996500',
    red: '#c62828',
    codeBg: '#f3f5f8',
    rowAlt: '#f9fafc',
  },
  solarizedDark: {
    kind: 'other',
    bg: '#002b36',
    panel: '#073642',
    chrome: '#00212b',
    border: '#194a56',
    fg: '#93a1a1',
    muted: '#657b83',
    accent: '#268bd2',
    green: '#859900',
    yellow: '#b58900',
    red: '#dc322f',
    codeBg: '#04303b',
    rowAlt: '#093c49',
  },
  solarizedLight: {
    kind: 'other',
    bg: '#fdf6e3',
    panel: '#eee8d5',
    chrome: '#e4dec9',
    border: '#d3cbb8',
    fg: '#586e75',
    muted: '#839496',
    accent: '#268bd2',
    green: '#859900',
    yellow: '#b58900',
    red: '#dc322f',
    codeBg: '#f5efdc',
    rowAlt: '#f3ecd8',
  },
  gruvbox: {
    kind: 'other',
    bg: '#282828',
    panel: '#32302f',
    chrome: '#1d2021',
    border: '#504945',
    fg: '#ebdbb2',
    muted: '#a89984',
    accent: '#83a598',
    green: '#b8bb26',
    yellow: '#fabd2f',
    red: '#fb4934',
    codeBg: '#242424',
    rowAlt: '#2e2c2b',
  },
  nord: {
    kind: 'other',
    bg: '#2e3440',
    panel: '#3b4252',
    chrome: '#262b36',
    border: '#4c566a',
    fg: '#eceff4',
    muted: '#9aa5b8',
    accent: '#88c0d0',
    green: '#a3be8c',
    yellow: '#ebcb8b',
    red: '#bf616a',
    codeBg: '#292e39',
    rowAlt: '#343b49',
  },
  dracula: {
    kind: 'other',
    bg: '#282a36',
    panel: '#313444',
    chrome: '#21222c',
    border: '#44475a',
    fg: '#f8f8f2',
    muted: '#94a0c4',
    accent: '#bd93f9',
    green: '#50fa7b',
    yellow: '#f1fa8c',
    red: '#ff5555',
    codeBg: '#232530',
    rowAlt: '#2e303e',
  },
  forest: {
    kind: 'other',
    bg: '#13201b',
    panel: '#1b2d26',
    chrome: '#0e1814',
    border: '#2d473d',
    fg: '#dfeee7',
    muted: '#8aa89c',
    accent: '#6fd1a6',
    green: '#8de09b',
    yellow: '#e3cc7a',
    red: '#e87c7c',
    codeBg: '#162620',
    rowAlt: '#192a23',
  },
}

const RES = {
  fhd: { width: 1920, height: 1080 },
  qhd: { width: 2560, height: 1440 },
  uhd: { width: 3840, height: 2160 },
}

function makeGen(kit) {
  const mixed = (len, alphabet = ALNUM) => {
    const core =
      kit.pick(UPPER, 2) +
      kit.pick(LOWER, 2) +
      kit.pick(DIG, 2) +
      kit.pick(alphabet, Math.max(0, len - 6))
    const arr = core.split('')
    for (let i = arr.length - 1; i > 0; i -= 1) {
      const j = Math.floor(kit.rnd() * (i + 1))
      const tmp = arr[i]
      arr[i] = arr[j]
      arr[j] = tmp
    }
    return arr.join('')
  }

  const trickyMixed = (len) => {
    const base = 'O0l1I' + mixed(Math.max(6, len - 5), TRICKY)
    return base.slice(0, len)
  }

  return {
    mixed,
    trickyMixed,
    hex: (n) => kit.pick(HEX, n),
    uuid: () =>
      [
        kit.pick(HEX, 8),
        kit.pick(HEX, 4),
        '4' + kit.pick(HEX, 3),
        kit.pick('89ab', 1) + kit.pick(HEX, 3),
        kit.pick(HEX, 12),
      ].join('-'),
    openai: () => ['sk', 'proj'].join('-') + '-' + mixed(48, ALNUM_DASH),
    openaiSvc: () => ['sk', 'svcacct'].join('-') + '-' + mixed(46, ALNUM_DASH),
    anthropic: () => ['sk', 'ant', 'api03'].join('-') + '-' + mixed(52, ALNUM_DASH),
    stripe: () => ['sk', 'live'].join('_') + '_51' + mixed(38),
    stripeRestricted: () => ['rk', 'live'].join('_') + '_51' + mixed(34),
    stripeWebhook: () => ['wh', 'sec'].join('') + '_' + mixed(36),
    github: () => ['gh', 'p'].join('') + '_' + mixed(36),
    githubPat: () => ['github', 'pat'].join('_') + '_11' + mixed(20) + '_' + mixed(42),
    githubOauth: () => ['gh', 'o'].join('') + '_' + mixed(36),
    awsId: () => ['AK', 'IA'].join('') + kit.pick(UPPER + DIG, 16),
    awsSecret: () => mixed(40, B64),
    google: () => ['AI', 'za', 'Sy'].join('') + mixed(33, ALNUM_DASH),
    slackBot: () =>
      ['xo', 'xb'].join('') +
      '-' +
      kit.pick(DIG, 12) +
      '-' +
      kit.pick(DIG, 12) +
      '-' +
      mixed(24),
    slackUser: () =>
      ['xo', 'xp'].join('') +
      '-' +
      kit.pick(DIG, 11) +
      '-' +
      kit.pick(DIG, 11) +
      '-' +
      mixed(24),
    discord: () => mixed(24) + '.' + mixed(6) + '.' + mixed(27, ALNUM_DASH),
    npm: () => ['np', 'm'].join('') + '_' + mixed(36),
    jwt: () =>
      ['ey', 'JhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9'].join('') +
      '.' +
      ['ey', 'JzdWIiOi'].join('') +
      mixed(34, B64URL) +
      '.' +
      mixed(43, B64URL),
    privateKey: (lines = 3) => {
      const head = ['-----BE', 'GIN PRI', 'VATE KEY-----'].join('')
      const tail = ['-----E', 'ND PRI', 'VATE KEY-----'].join('')
      const body = Array.from({ length: lines }, () => mixed(64, B64))
      return [head, ...body, tail].join('\n')
    },
    ecKey: () => {
      const head = ['-----BE', 'GIN EC PRI', 'VATE KEY-----'].join('')
      const tail = ['-----E', 'ND EC PRI', 'VATE KEY-----'].join('')
      return [head, mixed(64, B64), mixed(64, B64), tail].join('\n')
    },
    password: (len = 16) => mixed(len, ALNUM + PASS_EXTRA),
    token: (len = 34) => mixed(len),
    b64Noise: (len) => kit.pick(B64, len),
  }
}

function doc({ t, px, font = MONO, extraCss = '', body }) {
  return `<!doctype html>
<html>
<head>
<meta charset="utf-8">
<style>
* { box-sizing: border-box; }
html, body {
  margin: 0;
  padding: 0;
  width: 100vw;
  height: 100vh;
  overflow: hidden;
  background: ${t.bg};
  color: ${t.fg};
  font-family: ${font};
  font-size: ${px}px;
  line-height: 1.45;
  -webkit-font-smoothing: antialiased;
}
b { font-weight: inherit; }
.muted { color: ${t.muted}; }
.accent { color: ${t.accent}; }
.green { color: ${t.green}; }
.yellow { color: ${t.yellow}; }
.red { color: ${t.red}; }
.bold { font-weight: 600; }
.mono { font-family: ${MONO}; }
.sans { font-family: ${SANS}; }
.wrap { overflow-wrap: anywhere; word-break: break-word; }
.nowrap { white-space: pre; }
${extraCss}
</style>
</head>
<body>${body}</body>
</html>`
}

function editorHtml({
  t,
  px,
  font = MONO,
  tabs = ['config.ts'],
  activeTab = 0,
  files = ['src/', '  index.ts', '  config.ts', '.env', 'package.json'],
  lines = [],
  rightPane = null,
  bottomPane = null,
  wrap = false,
  dense = false,
  sidebar = true,
}) {
  const pad = dense ? '6px 10px' : '12px 16px'
  const lh = dense ? '1.3' : '1.48'
  const renderLines = (arr, start = 1) =>
    arr
      .map(
        (line, i) =>
          `<div class="ln"><span class="lno">${start + i}</span><span class="code ${wrap ? 'wrap' : ''}">${line}</span></div>`
      )
      .join('')

  const body = `
  <div class="ide">
    <div class="titlebar">
      <span class="dots"><i></i><i></i><i></i></span>
      <span class="sans muted">linden-workspace — ${tabs[activeTab]}</span>
      <span class="sans muted">UTF-8  LF</span>
    </div>
    <div class="main">
      ${
        sidebar
          ? `<div class="side sans">
              <div class="side-h">EXPLORER</div>
              ${files.map((f) => `<div class="file">${f}</div>`).join('')}
            </div>`
          : ''
      }
      <div class="center">
        <div class="tabs sans">
          ${tabs
            .map(
              (tab, idx) =>
                `<div class="tab ${idx === activeTab ? 'active' : ''}">${tab}</div>`
            )
            .join('')}
        </div>
        <div class="panes">
          <div class="pane">${renderLines(lines)}</div>
          ${
            rightPane
              ? `<div class="pane split-right">
                  <div class="subtab sans">${rightPane.title}</div>
                  ${renderLines(rightPane.lines, rightPane.start || 1)}
                </div>`
              : ''
          }
        </div>
        ${
          bottomPane
            ? `<div class="bottom">
                <div class="subtab sans">${bottomPane.title}</div>
                <div class="bottom-body">${bottomPane.html}</div>
              </div>`
            : ''
        }
      </div>
    </div>
    <div class="status sans"><span>main</span><span>Ln 14, Col 22</span><span>Spaces: 2</span></div>
  </div>`

  const extraCss = `
.ide { display: flex; flex-direction: column; width: 100vw; height: 100vh; }
.titlebar { display: flex; justify-content: space-between; align-items: center; padding: 6px 12px; background: ${t.chrome}; border-bottom: 1px solid ${t.border}; font-size: ${Math.max(11, px - 2)}px; flex: none; }
.dots { display: inline-flex; gap: 6px; }
.dots i { display: inline-block; width: 9px; height: 9px; border-radius: 50%; background: ${t.border}; }
.main { display: flex; flex: 1; min-height: 0; }
.side { width: 175px; flex: none; background: ${t.panel}; border-right: 1px solid ${t.border}; padding: 10px; font-size: ${Math.max(11, px - 2)}px; color: ${t.muted}; }
.side-h { font-size: 10px; letter-spacing: 0.08em; margin-bottom: 8px; }
.file { padding: 2px 4px; white-space: pre; overflow: hidden; text-overflow: ellipsis; }
.center { display: flex; flex-direction: column; flex: 1; min-width: 0; }
.tabs { display: flex; background: ${t.chrome}; border-bottom: 1px solid ${t.border}; flex: none; font-size: ${Math.max(11, px - 1)}px; }
.tab { padding: 6px 14px; color: ${t.muted}; border-right: 1px solid ${t.border}; }
.tab.active { background: ${t.bg}; color: ${t.fg}; border-top: 2px solid ${t.accent}; }
.panes { display: flex; flex: 1; min-height: 0; }
.pane { flex: 1; min-width: 0; padding: ${pad}; overflow: hidden; line-height: ${lh}; }
.split-right { border-left: 1px solid ${t.border}; background: ${t.codeBg}; }
.subtab { font-size: ${Math.max(11, px - 2)}px; color: ${t.muted}; padding-bottom: 6px; margin-bottom: 6px; border-bottom: 1px solid ${t.border}; }
.ln { display: flex; gap: 12px; }
.lno { width: 32px; flex: none; text-align: right; color: ${t.muted}; user-select: none; }
.code { flex: 1; min-width: 0; white-space: pre-wrap; }
.bottom { height: 34%; flex: none; border-top: 1px solid ${t.border}; background: ${t.panel}; padding: 8px 14px; overflow: hidden; }
.bottom-body { white-space: pre-wrap; overflow-wrap: anywhere; }
.status { display: flex; gap: 18px; padding: 3px 12px; background: ${t.chrome}; border-top: 1px solid ${t.border}; color: ${t.muted}; font-size: 11px; flex: none; }`

  return doc({ t, px, font, extraCss, body })
}

function terminalHtml({
  t,
  px,
  font = MONO,
  title = 'zsh — ~/src/acorn-api',
  blocks = [],
  splitRight = null,
  narrowWidth = null,
}) {
  const renderBlock = (arr) =>
    arr.map((line) => `<div class="tline wrap">${line}</div>`).join('')
  const body = `
  <div class="term">
    <div class="tbar sans"><span>${title}</span><span class="muted">120x38</span></div>
    <div class="tbody">
      <div class="tpane" ${narrowWidth ? `style="max-width:${narrowWidth}px;border-right:1px solid ${t.border};"` : ''}>
        ${renderBlock(blocks)}
      </div>
      ${
        splitRight
          ? `<div class="tpane tsplit">${renderBlock(splitRight)}</div>`
          : ''
      }
    </div>
  </div>`
  const extraCss = `
.term { display: flex; flex-direction: column; width: 100vw; height: 100vh; }
.tbar { display: flex; justify-content: space-between; padding: 7px 14px; background: ${t.chrome}; border-bottom: 1px solid ${t.border}; font-size: ${Math.max(11, px - 2)}px; flex: none; }
.tbody { display: flex; flex: 1; min-height: 0; }
.tpane { flex: 1; min-width: 0; padding: 14px 18px; white-space: pre-wrap; overflow: hidden; }
.tsplit { border-left: 1px solid ${t.border}; background: ${t.codeBg}; }
.tline { margin-bottom: 2px; }`
  return doc({ t, px, font, extraCss, body })
}

function dashboardHtml({
  t,
  px,
  brand = 'Acorn Cloud',
  nav = ['Overview', 'Deployments', 'API Keys', 'Webhooks', 'Settings'],
  activeNav = 2,
  heading = 'API Keys',
  sub = 'Production workspace · us-east-1',
  content = '',
}) {
  const body = `
  <div class="dash">
    <aside class="dnav">
      <div class="brand bold">${brand}</div>
      ${nav
        .map(
          (item, i) =>
            `<div class="nav-i ${i === activeNav ? 'on' : ''}">${item}</div>`
        )
        .join('')}
    </aside>
    <main class="dmain">
      <header class="dhead">
        <div>
          <div class="h1 bold">${heading}</div>
          <div class="muted sub">${sub}</div>
        </div>
        <div class="btn">+ New credential</div>
      </header>
      <div class="dbody">${content}</div>
    </main>
  </div>`
  const extraCss = `
.dash { display: flex; width: 100vw; height: 100vh; font-family: ${SANS}; }
.dnav { width: 200px; flex: none; background: ${t.panel}; border-right: 1px solid ${t.border}; padding: 16px 12px; }
.brand { font-size: ${px + 2}px; margin-bottom: 16px; color: ${t.fg}; }
.nav-i { padding: 7px 10px; border-radius: 6px; color: ${t.muted}; margin-bottom: 2px; }
.nav-i.on { background: ${t.codeBg}; color: ${t.fg}; border: 1px solid ${t.border}; }
.dmain { flex: 1; min-width: 0; display: flex; flex-direction: column; padding: 20px 26px; overflow: hidden; }
.dhead { display: flex; justify-content: space-between; align-items: center; padding-bottom: 14px; border-bottom: 1px solid ${t.border}; margin-bottom: 16px; flex: none; }
.h1 { font-size: ${px + 5}px; }
.sub { font-size: ${Math.max(11, px - 2)}px; margin-top: 2px; }
.btn { padding: 6px 12px; border-radius: 6px; background: ${t.accent}; color: #fff; font-size: ${Math.max(11, px - 1)}px; }
.dbody { flex: 1; min-height: 0; overflow: hidden; }
.card { background: ${t.panel}; border: 1px solid ${t.border}; border-radius: 8px; padding: 14px 16px; margin-bottom: 14px; }
table { width: 100%; border-collapse: collapse; table-layout: fixed; }
th, td { text-align: left; padding: 9px 10px; border-bottom: 1px solid ${t.border}; vertical-align: top; overflow-wrap: anywhere; }
th { color: ${t.muted}; font-weight: 600; font-size: ${Math.max(11, px - 2)}px; text-transform: uppercase; letter-spacing: 0.04em; }
tr:nth-child(even) td { background: ${t.rowAlt}; }
.pill { display: inline-block; padding: 2px 8px; border-radius: 99px; font-size: ${Math.max(10, px - 3)}px; background: ${t.codeBg}; border: 1px solid ${t.border}; color: ${t.muted}; }
.codebox { font-family: ${MONO}; background: ${t.codeBg}; border: 1px solid ${t.border}; border-radius: 6px; padding: 10px 12px; white-space: pre-wrap; overflow-wrap: anywhere; }`
  return doc({ t, px, font: SANS, extraCss, body })
}

function notebookHtml({ t, px, title = 'eval_pipeline.ipynb', cells = [] }) {
  const body = `
  <div class="nb">
    <div class="nbar sans"><span class="bold">${title}</span><span class="muted">Python 3.12 · Idle</span></div>
    <div class="cells">
      ${cells
        .map((cell) => {
          if (cell.md) {
            return `<div class="cell md sans">${cell.md}</div>`
          }
          return `<div class="cell">
            <div class="crow">
              <div class="cin mono muted">In [${cell.n}]:</div>
              <div class="csrc mono wrap">${cell.code}</div>
            </div>
            ${
              cell.out
                ? `<div class="crow out">
                    <div class="cin mono muted">Out[${cell.n}]:</div>
                    <div class="cout mono wrap">${cell.out}</div>
                  </div>`
                : ''
            }
          </div>`
        })
        .join('')}
    </div>
  </div>`
  const extraCss = `
.nb { display: flex; flex-direction: column; width: 100vw; height: 100vh; }
.nbar { display: flex; justify-content: space-between; padding: 9px 18px; background: ${t.chrome}; border-bottom: 1px solid ${t.border}; flex: none; }
.cells { flex: 1; padding: 16px 28px; overflow: hidden; }
.cell { margin-bottom: 14px; }
.md { padding: 4px 0 8px 74px; color: ${t.fg}; }
.crow { display: flex; gap: 12px; }
.cin { width: 62px; flex: none; text-align: right; padding-top: 8px; font-size: ${Math.max(11, px - 2)}px; }
.csrc { flex: 1; min-width: 0; background: ${t.panel}; border: 1px solid ${t.border}; border-radius: 6px; padding: 8px 12px; white-space: pre-wrap; }
.crow.out { margin-top: 6px; }
.cout { flex: 1; min-width: 0; padding: 6px 12px; white-space: pre-wrap; color: ${t.fg}; }`
  return doc({ t, px, font: SANS, extraCss, body })
}

function chatHtml({ t, px, channel = '#deploy-ops', messages = [] }) {
  const body = `
  <div class="chat">
    <aside class="cside sans">
      <div class="bold" style="margin-bottom:12px;">Quartz Team</div>
      <div class="ch muted"># general</div>
      <div class="ch on">${channel}</div>
      <div class="ch muted"># backend</div>
      <div class="ch muted"># incidents</div>
    </aside>
    <main class="cmain sans">
      <div class="chead bold">${channel}</div>
      <div class="msgs">
        ${messages
          .map(
            (m) => `<div class="msg">
              <div class="mmeta"><span class="bold">${m.who}</span> <span class="muted">${m.at}</span></div>
              <div class="mbody">${m.html}</div>
            </div>`
          )
          .join('')}
      </div>
    </main>
  </div>`
  const extraCss = `
.chat { display: flex; width: 100vw; height: 100vh; }
.cside { width: 180px; flex: none; background: ${t.panel}; border-right: 1px solid ${t.border}; padding: 14px 12px; }
.ch { padding: 5px 8px; border-radius: 5px; margin-bottom: 2px; }
.ch.on { background: ${t.codeBg}; color: ${t.fg}; }
.cmain { flex: 1; min-width: 0; display: flex; flex-direction: column; }
.chead { padding: 10px 20px; border-bottom: 1px solid ${t.border}; background: ${t.chrome}; flex: none; }
.msgs { flex: 1; padding: 16px 22px; overflow: hidden; }
.msg { margin-bottom: 16px; }
.mmeta { font-size: ${Math.max(11, px - 1)}px; margin-bottom: 4px; }
.mbody { overflow-wrap: anywhere; }
pre { font-family: ${MONO}; background: ${t.codeBg}; border: 1px solid ${t.border}; border-radius: 6px; padding: 10px 12px; margin: 6px 0; white-space: pre-wrap; overflow-wrap: anywhere; }
code { font-family: ${MONO}; background: ${t.codeBg}; padding: 1px 5px; border-radius: 4px; }`
  return doc({ t, px, font: SANS, extraCss, body })
}

function docsHtml({ t, px, font = SANS, title = 'Deployment Runbook', content = '' }) {
  const body = `
  <div class="docs">
    <aside class="toc sans">
      <div class="bold" style="margin-bottom:10px;">Pebble Docs</div>
      <div class="muted" style="margin-bottom:6px;">Getting started</div>
      <div class="accent" style="margin-bottom:6px;">${title}</div>
      <div class="muted" style="margin-bottom:6px;">Environments</div>
      <div class="muted">Troubleshooting</div>
    </aside>
    <article class="art">
      <h1 class="bold">${title}</h1>
      ${content}
    </article>
  </div>`
  const extraCss = `
.docs { display: flex; width: 100vw; height: 100vh; }
.toc { width: 190px; flex: none; background: ${t.panel}; border-right: 1px solid ${t.border}; padding: 18px 14px; font-size: ${Math.max(11, px - 1)}px; }
.art { flex: 1; min-width: 0; padding: 22px 32px; overflow: hidden; }
h1 { margin: 0 0 12px 0; font-size: ${px + 8}px; }
h2 { margin: 16px 0 8px 0; font-size: ${px + 3}px; }
p { margin: 0 0 10px 0; }
pre { font-family: ${MONO}; background: ${t.codeBg}; border: 1px solid ${t.border}; border-radius: 6px; padding: 10px 12px; white-space: pre-wrap; overflow-wrap: anywhere; margin: 8px 0 12px 0; }
code { font-family: ${MONO}; background: ${t.codeBg}; padding: 1px 5px; border-radius: 4px; overflow-wrap: anywhere; }
table { width: 100%; border-collapse: collapse; margin: 10px 0; table-layout: fixed; }
th, td { text-align: left; padding: 7px 10px; border: 1px solid ${t.border}; overflow-wrap: anywhere; }
th { background: ${t.panel}; }`
  return doc({ t, px, font, extraCss, body })
}

export function screens(kit) {
  const g = makeGen(kit)
  const E = (s) => kit.esc(String(s))
  const S = (kind, val) => `<b data-k="${kind}">${E(val)}</b>`

  const list = []
  const add = ({ name, situation, listed, theme, px, scale, res, html }) => {
    const { width, height } = RES[res]
    list.push({ name, situation, listed, theme: theme.kind, px, scale, width, height, html })
  }

  // =========================================================================
  // PART 1: 50 LISTED SCREENS (160+ secrets across all covered rules/shapes)
  // =========================================================================

  // 1. Dark editor .env with OpenAI, Anthropic, Stripe, GitHub
  add({
    name: 'editor-dotenv-dark-core-keys',
    situation: 'Dark code editor showing a local .env file with four provider keys',
    listed: true,
    theme: THEMES.dark,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 14,
      tabs: ['.env.local', 'server.ts', 'package.json'],
      lines: [
        '<span class="muted"># Local development environment</span>',
        'NODE_ENV=development',
        'PORT=4100',
        `OPENAI_API_KEY=${S('openai', g.openai())}`,
        `ANTHROPIC_API_KEY=${S('anthropic', g.anthropic())}`,
        `STRIPE_SECRET_KEY=${S('stripe', g.stripe())}`,
        `GITHUB_TOKEN=${S('github', g.github())}`,
        'LOG_LEVEL=debug',
        'FEATURE_FLAGS=alpha,metrics',
      ],
    }),
  })

  // 2. Light editor JSON config with AWS, Google, npm, webhook secret
  add({
    name: 'editor-json-light-cloud-config',
    situation: 'Light code editor showing a JSON service config with cloud credentials',
    listed: true,
    theme: THEMES.light,
    px: 15,
    scale: 1.25,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.light,
      px: 15,
      tabs: ['runtime.config.json', 'schema.ts'],
      lines: [
        '{',
        '  "service": "acorn-worker",',
        '  "region": "eu-west-1",',
        '  "aws": {',
        `    "accessKeyId": "${S('aws_id', g.awsId())}",`,
        `    "secretAccessKey": "${S('aws_secret', g.awsSecret())}"`,
        '  },',
        '  "maps": {',
        `    "apiKey": "${S('google', g.google())}"`,
        '  },',
        '  "registry": {',
        `    "authToken": "${S('npm', g.npm())}"`,
        '  },',
        '  "webhook": {',
        `    "signingSecret": "${S('stripe', g.stripeWebhook())}"`,
        '  }',
        '}',
      ],
    }),
  })

  // 3. Solarized dark editor YAML docker-compose with URL passwords & tokens
  add({
    name: 'editor-yaml-solarized-docker-compose',
    situation: 'Solarized dark editor showing docker-compose.yml with database URLs and passwords',
    listed: true,
    theme: THEMES.solarizedDark,
    px: 13,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.solarizedDark,
      px: 13,
      tabs: ['docker-compose.yml', 'Dockerfile'],
      lines: [
        'services:',
        '  postgres:',
        '    image: postgres:16-alpine',
        '    environment:',
        '      POSTGRES_USER: cedar_app',
        `      POSTGRES_PASSWORD: ${S('password', g.password(16))}`,
        '      POSTGRES_DB: cedar_prod',
        '  redis:',
        '    image: redis:7-alpine',
        `    command: ["redis-server", "--requirepass", "${S('password', g.password(18))}"]`,
        '  api:',
        '    build: .',
        '    environment:',
        `      DATABASE_URL: postgres://cedar_app:${S('url_password', g.token(20))}@postgres:5432/cedar_prod`,
        `      REDIS_URL: redis://default:${S('url_password', g.token(18))}@redis:6379/0`,
        `      SESSION_SECRET: ${S('token', g.hex(32))}`,
      ],
    }),
  })

  // 4. Nord editor GitHub Actions CI YAML
  add({
    name: 'editor-ci-yaml-nord-workflow',
    situation: 'Nord themed editor showing a CI workflow file with hardcoded tokens',
    listed: true,
    theme: THEMES.nord,
    px: 14,
    scale: 1.5,
    res: 'qhd',
    html: editorHtml({
      t: THEMES.nord,
      px: 14,
      tabs: ['release.yml', 'ci.yml'],
      lines: [
        'name: Release packages',
        'on:',
        '  push:',
        '    tags: ["v*"]',
        'jobs:',
        '  publish:',
        '    runs-on: ubuntu-latest',
        '    env:',
        `      NPM_TOKEN: ${S('npm', g.npm())}`,
        `      GH_RELEASE_TOKEN: ${S('github', g.githubPat())}`,
        `      SLACK_BOT_TOKEN: ${S('slack', g.slackBot())}`,
        '    steps:',
        '      - uses: actions/checkout@v4',
        '      - run: npm publish --access public',
      ],
    }),
  })

  // 5. Gruvbox editor MCP JSON config
  add({
    name: 'editor-mcp-json-gruvbox',
    situation: 'Gruvbox editor showing an MCP server JSON config with env keys',
    listed: true,
    theme: THEMES.gruvbox,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.gruvbox,
      px: 14,
      tabs: ['mcp.json'],
      lines: [
        '{',
        '  "mcpServers": {',
        '    "github": {',
        '      "command": "npx",',
        '      "args": ["-y", "@example/mcp-github"],',
        '      "env": {',
        `        "GITHUB_PERSONAL_ACCESS_TOKEN": "${S('github', g.githubOauth())}"`,
        '      }',
        '    },',
        '    "billing": {',
        '      "command": "node",',
        '      "args": ["dist/billing-mcp.js"],',
        '      "env": {',
        `        "STRIPE_RESTRICTED_KEY": "${S('stripe', g.stripeRestricted())}",`,
        `        "INTERNAL_API_TOKEN": "${S('token', g.token(32))}"`,
        '      }',
        '    }',
        '  }',
        '}',
      ],
    }),
  })

  // 6. Dark split-pane editor (.env on left, client.ts on right)
  add({
    name: 'editor-split-pane-dark-env-and-code',
    situation: 'Dark split-pane editor with .env on the left and TypeScript code on the right',
    listed: true,
    theme: THEMES.dark,
    px: 13,
    scale: 1.5,
    res: 'qhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 13,
      wrap: true,
      tabs: ['.env', 'client.ts'],
      lines: [
        'APP_NAME=quartz-sync',
        `OPENAI_KEY=${S('openai', g.openai())}`,
        `SLACK_TOKEN=${S('slack', g.slackUser())}`,
        `DISCORD_BOT_TOKEN=${S('discord', g.discord())}`,
      ],
      rightPane: {
        title: 'client.ts',
        lines: [
          'export async function callGateway(body: string) {',
          '  const headers = {',
          `    Authorization: "Bearer ${S('jwt', g.jwt())}",`,
          `    "X-Api-Key": "${S('token', g.token(30))}",`,
          '  };',
          '  return fetch("https://api.quartz.internal/v2/run", {',
          '    method: "POST", headers, body,',
          '  });',
          '}',
        ],
      },
    }),
  })

  // 7. Dense full-page light editor (little whitespace, 42 lines)
  add({
    name: 'editor-dense-light-full-python-module',
    situation: 'Full light editor page packed with Python settings and embedded secrets',
    listed: true,
    theme: THEMES.light,
    px: 12,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.light,
      px: 12,
      dense: true,
      tabs: ['settings.py', 'models.py', 'tasks.py'],
      lines: [
        'from pathlib import Path',
        'BASE_DIR = Path(__file__).resolve().parent',
        'DEBUG = False',
        'ALLOWED_HOSTS = ["app.northwind.example", "api.northwind.example"]',
        'INSTALLED_APPS = ["core", "billing", "webhooks", "audit"]',
        'MIDDLEWARE = ["security", "session", "common", "csrf", "auth"]',
        'ROOT_URLCONF = "northwind.urls"',
        'WSGI_APPLICATION = "northwind.wsgi.application"',
        'DATABASES = {',
        '    "default": {',
        '        "ENGINE": "db.backends.postgresql",',
        '        "NAME": "northwind_prod",',
        '        "USER": "nw_service",',
        `        "PASSWORD": "${S('password', g.password(18))}",`,
        '        "HOST": "10.24.0.18",',
        '        "PORT": "5432",',
        '    }',
        '}',
        'CACHES = {"default": {"BACKEND": "cache.redis", "LOCATION": "redis://10.24.0.19:6379/1"}}',
        'LANGUAGE_CODE = "en-us"',
        'TIME_ZONE = "UTC"',
        'USE_TZ = True',
        'STATIC_URL = "/static/"',
        'DEFAULT_AUTO_FIELD = "db.models.BigAutoField"',
        'EMAIL_HOST = "smtp.mail.internal"',
        'EMAIL_PORT = 587',
        'EMAIL_HOST_USER = "mailer"',
        `EMAIL_HOST_PASSWORD = "${S('password', g.password(14))}"`,
        'EMAIL_USE_TLS = True',
        `SECRET_KEY = "${S('token', g.token(44))}"`,
        `ANTHROPIC_API_KEY = "${S('anthropic', g.anthropic())}"`,
        'RATE_LIMIT_PER_MINUTE = 240',
        'SESSION_COOKIE_AGE = 86400',
        'SESSION_COOKIE_SECURE = True',
        'CSRF_COOKIE_SECURE = True',
        'SECURE_HSTS_SECONDS = 31536000',
        'METRICS_PREFIX = "nw_prod"',
        'TRACING_SAMPLE_RATE = 0.05',
        `GOOGLE_MAPS_KEY = "${S('google', g.google())}"`,
        'WORKER_CONCURRENCY = 8',
        'QUEUE_VISIBILITY_TIMEOUT = 120',
      ],
    }),
  })

  // 8. Dracula editor with Kubernetes Secret manifest (stringData + PEM)
  add({
    name: 'editor-k8s-secret-dracula-pem',
    situation: 'Dracula themed editor showing a Kubernetes Secret YAML with private key',
    listed: true,
    theme: THEMES.dracula,
    px: 13,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dracula,
      px: 13,
      tabs: ['k8s-secret.yaml'],
      lines: [
        'apiVersion: v1',
        'kind: Secret',
        'metadata:',
        '  name: linden-signing',
        '  namespace: prod',
        'type: Opaque',
        'stringData:',
        `  jwt_token: ${S('jwt', g.jwt())}`,
        `  signing_secret: ${S('token', g.token(32))}`,
        '  tls.key: |',
        '    ' + S('private_key', g.privateKey(3).split('\n').join('\n    ')),
      ],
    }),
  })

  // 9. Solarized light editor with TOML config (wrangler/fly style)
  add({
    name: 'editor-toml-solarized-light',
    situation: 'Solarized light editor showing a TOML deploy config with credentials',
    listed: true,
    theme: THEMES.solarizedLight,
    px: 15,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.solarizedLight,
      px: 15,
      tabs: ['deploy.toml', 'Cargo.toml'],
      lines: [
        '[app]',
        'name = "pebble-edge"',
        'primary_region = "ams"',
        '',
        '[secrets]',
        `openai_token = "${S('openai', g.openaiSvc())}"`,
        `aws_key_id = "${S('aws_id', g.awsId())}"`,
        `aws_secret_key = "${S('aws_secret', g.awsSecret())}"`,
        `db_credential = "${S('password', g.password(16))}"`,
      ],
    }),
  })

  // 10. Dark editor with bottom terminal split
  add({
    name: 'editor-bottom-terminal-split-dark',
    situation: 'Dark editor with a bottom terminal pane both showing secrets',
    listed: true,
    theme: THEMES.dark,
    px: 14,
    scale: 2,
    res: 'uhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 14,
      tabs: ['payments.ts'],
      lines: [
        'import Stripe from "stripe";',
        `const stripeKey = "${S('stripe', g.stripe())}";`,
        'export const billing = new Stripe(stripeKey);',
        `export const webhookSecret = "${S('stripe', g.stripeWebhook())}";`,
      ],
      bottomPane: {
        title: 'TERMINAL — zsh',
        html:
          `$ env | grep -E "TOKEN|KEY"\n` +
          `GITHUB_TOKEN=${S('github', g.github())}\n` +
          `NPM_AUTH_TOKEN=${S('npm', g.npm())}`,
      },
    }),
  })

  // 11. Dark editor at 10 px on 4K scale 2 (small text test)
  add({
    name: 'editor-small-10px-4k-scaled',
    situation: 'Dark editor at 10 px text on a 4K display at 2x scale',
    listed: true,
    theme: THEMES.dark,
    px: 10,
    scale: 2,
    res: 'uhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 10,
      dense: true,
      tabs: ['.env.staging'],
      lines: [
        'ENV=staging',
        `OPENAI_API_KEY=${S('openai', g.openai())}`,
        `STRIPE_KEY=${S('stripe', g.stripe())}`,
        `AWS_ACCESS_KEY_ID=${S('aws_id', g.awsId())}`,
        `AWS_SECRET_ACCESS_KEY=${S('aws_secret', g.awsSecret())}`,
      ],
    }),
  })

  // 12. Light editor at 11 px at 1.25 scale with wrapped long lines
  add({
    name: 'editor-small-11px-light-wrapped',
    situation: 'Light editor at 11 px text with narrow wrapped secret lines at 1.25x scale',
    listed: true,
    theme: THEMES.light,
    px: 11,
    scale: 1.25,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.light,
      px: 11,
      wrap: true,
      tabs: ['auth.env'],
      lines: [
        `ANTHROPIC_API_KEY=${S('anthropic', g.anthropic())}`,
        `SERVICE_JWT=${S('jwt', g.jwt())}`,
        `GITHUB_PAT=${S('github', g.githubPat())}`,
      ],
      rightPane: {
        title: 'notes.txt',
        lines: [
          `WEBHOOK_PASS=${S('password', g.password(22))}`,
          `API_BEARER=${S('token', g.token(42))}`,
        ],
      },
    }),
  })

  // 13. Dark terminal: cat .env
  add({
    name: 'terminal-cat-dotenv-dark',
    situation: 'Dark terminal printing a .env file with cat',
    listed: true,
    theme: THEMES.dark,
    px: 15,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.dark,
      px: 15,
      blocks: [
        '<span class="green">dev@workstation</span>:<span class="accent">~/acorn-api</span>$ cat .env',
        'PORT=8080',
        `DATABASE_URL=postgresql://acorn:${S('url_password', g.token(22))}@db.acorn.internal:5432/prod`,
        `OPENAI_API_KEY=${S('openai', g.openai())}`,
        `STRIPE_SECRET_KEY=${S('stripe', g.stripe())}`,
        `SLACK_WEBHOOK_TOKEN=${S('slack', g.slackBot())}`,
        '<span class="green">dev@workstation</span>:<span class="accent">~/acorn-api</span>$ ',
      ],
    }),
  })

  // 14. Light terminal: curl with Bearer JWT and API key headers
  add({
    name: 'terminal-curl-headers-light',
    situation: 'Light terminal running curl commands with Bearer JWT and API key headers',
    listed: true,
    theme: THEMES.light,
    px: 14,
    scale: 1.5,
    res: 'qhd',
    html: terminalHtml({
      t: THEMES.light,
      px: 14,
      blocks: [
        '$ curl -sS https://api.linden.example/v1/deploy \\',
        `  -H "Authorization: Bearer ${S('jwt', g.jwt())}" \\`,
        `  -H "X-Service-Token: ${S('token', g.token(34))}" \\`,
        '  -d \'{"env":"prod"}\'',
        '{"status":"queued","id":"dep_0192"}',
        '',
        `$ curl -u admin:${S('url_password', g.password(14))} https://metrics.linden.internal/health`,
        'ok',
      ],
    }),
  })

  // 15. Dark terminal: printenv dump with many safe lines + 4 secrets
  add({
    name: 'terminal-printenv-mixed-dark',
    situation: 'Dark terminal running printenv with ordinary shell variables and four secrets',
    listed: true,
    theme: THEMES.dark,
    px: 13,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.dark,
      px: 13,
      blocks: [
        '$ printenv | sort',
        'COLORTERM=truecolor',
        'EDITOR=nvim',
        'HOME=/home/builder',
        'LANG=en_US.UTF-8',
        `AWS_ACCESS_KEY_ID=${S('aws_id', g.awsId())}`,
        `AWS_SECRET_ACCESS_KEY=${S('aws_secret', g.awsSecret())}`,
        'PATH=/usr/local/bin:/usr/bin:/bin',
        'PWD=/home/builder/src/linden',
        'SHELL=/bin/zsh',
        'TERM=xterm-256color',
        `GOOGLE_API_KEY=${S('google', g.google())}`,
        `NPM_TOKEN=${S('npm', g.npm())}`,
        'USER=builder',
        'XDG_CONFIG_HOME=/home/builder/.config',
      ],
    }),
  })

  // 16. Forest terminal: cat PEM private key (EC + PKCS8)
  add({
    name: 'terminal-pem-private-key-forest',
    situation: 'Dark green terminal showing PEM private keys printed to stdout',
    listed: true,
    theme: THEMES.forest,
    px: 13,
    scale: 1.25,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.forest,
      px: 13,
      blocks: [
        '$ cat deploy/signing.pem',
        S('private_key', g.privateKey(3)),
        '',
        '$ cat deploy/ec-key.pem',
        S('private_key', g.ecKey()),
      ],
    }),
  })

  // 17. Dark narrow tmux split terminal forcing long secrets to wrap
  add({
    name: 'terminal-tmux-narrow-wrap-dark',
    situation: 'Dark tmux split terminal where long keys wrap across multiple lines',
    listed: true,
    theme: THEMES.dark,
    px: 16,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.dark,
      px: 16,
      narrowWidth: 520,
      blocks: [
        '$ echo $ANTHROPIC_API_KEY',
        S('anthropic', g.anthropic()),
        '$ echo $OPENAI_API_KEY',
        S('openai', g.openai()),
      ],
      splitRight: [
        '$ echo $GITHUB_PAT',
        S('github', g.githubPat()),
        '$ echo $SESSION_JWT',
        S('jwt', g.jwt()),
      ],
    }),
  })

  // 18. Gruvbox terminal: docker inspect JSON Env array
  add({
    name: 'terminal-docker-inspect-gruvbox',
    situation: 'Gruvbox terminal showing docker inspect environment JSON with secrets',
    listed: true,
    theme: THEMES.gruvbox,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.gruvbox,
      px: 14,
      blocks: [
        '$ docker inspect --format "{{json .Config.Env}}" acorn-api | jq',
        '[',
        '  "PATH=/usr/local/sbin:/usr/local/bin:/usr/bin",',
        '  "NODE_ENV=production",',
        `  "STRIPE_SECRET_KEY=${S('stripe', g.stripe())}",`,
        `  "DISCORD_TOKEN=${S('discord', g.discord())}",`,
        `  "DB_PASS=${S('password', g.password(16))}",`,
        `  "SIGNING_KEY=${S('token', g.hex(40))}"`,
        ']',
      ],
    }),
  })

  // 19. Dark terminal at 11 px with Courier New fallback font
  add({
    name: 'terminal-courier-11px-dark',
    situation: 'Dark terminal using Courier New at 11 px showing export commands',
    listed: true,
    theme: THEMES.dark,
    px: 11,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.dark,
      px: 11,
      font: MONO_ALT,
      blocks: [
        `$ export OPENAI_API_KEY="${S('openai', g.openai())}"`,
        `$ export SLACK_BOT_TOKEN="${S('slack', g.slackBot())}"`,
        `$ export REDIS_PASSWORD="${S('password', g.password(18))}"`,
        `$ export MY_RAW_CREDENTIAL="${S('token', g.token(36))}"`,
      ],
    }),
  })

  // 20. Light terminal: HTTP server debug trace dumping request headers
  add({
    name: 'terminal-http-trace-light',
    situation: 'Light terminal showing verbose HTTP request logs with auth headers',
    listed: true,
    theme: THEMES.light,
    px: 13,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.light,
      px: 13,
      blocks: [
        '2026-12-22T14:02:11Z DEBUG http_client > POST /v1/messages HTTP/2',
        '2026-12-22T14:02:11Z DEBUG http_client > host: api.provider.example',
        `2026-12-22T14:02:11Z DEBUG http_client > x-api-key: ${S('anthropic', g.anthropic())}`,
        '2026-12-22T14:02:11Z DEBUG http_client > content-type: application/json',
        '2026-12-22T14:02:12Z DEBUG http_client < 200 OK (412 ms)',
        '2026-12-22T14:02:14Z DEBUG http_client > GET /v1/charges HTTP/2',
        `2026-12-22T14:02:14Z DEBUG http_client > authorization: Bearer ${S('stripe', g.stripe())}`,
        `2026-12-22T14:02:14Z DEBUG http_client > x-webhook-secret: ${S('stripe', g.stripeWebhook())}`,
      ],
    }),
  })

  // 21. Dark terminal: .npmrc and .netrc files
  add({
    name: 'terminal-npmrc-netrc-dark',
    situation: 'Dark terminal showing .npmrc and .netrc auth tokens',
    listed: true,
    theme: THEMES.dark,
    px: 15,
    scale: 1.5,
    res: 'qhd',
    html: terminalHtml({
      t: THEMES.dark,
      px: 15,
      blocks: [
        '$ cat ~/.npmrc',
        `//registry.npmjs.org/:_authToken=${S('npm', g.npm())}`,
        '@acorn:registry=https://npm.pkg.github.com',
        `//npm.pkg.github.com/:_authToken=${S('github', g.github())}`,
        '',
        '$ cat ~/.netrc',
        'machine git.internal.example',
        '  login deploy-bot',
        `  password ${S('password', g.password(20))}`,
      ],
    }),
  })

  // 22. Solarized dark terminal: database & AMQP URLs with embedded passwords
  add({
    name: 'terminal-url-passwords-solarized',
    situation: 'Solarized dark terminal showing database and queue connection URIs',
    listed: true,
    theme: THEMES.solarizedDark,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.solarizedDark,
      px: 14,
      blocks: [
        `$ psql "postgres://svc_billing:${S('url_password', g.token(20))}@pg-primary.internal:5432/ledger?sslmode=require"`,
        `$ mongosh "mongodb+srv://cluster_rw:${S('url_password', g.token(18))}@cluster0.cedar.internal/events"`,
        `$ amqp-consume -u "amqps://worker:${S('url_password', g.password(16))}@mq.cedar.internal:5671/prod"`,
        `$ curl "https://ci_bot:${S('url_password', g.token(22))}@artifacts.cedar.internal/latest.tar.gz"`,
      ],
    }),
  })

  // 23. Dark web dashboard: API keys table with wide column gap
  add({
    name: 'dashboard-api-keys-table-dark',
    situation: 'Dark web dashboard showing an API keys table with wide gaps between names and values',
    listed: true,
    theme: THEMES.dark,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.dark,
      px: 14,
      heading: 'API Keys',
      content: `
      <div class="card">
        <table>
          <thead><tr><th style="width:24%">Credential Name</th><th style="width:14%">Scope</th><th style="width:48%">Secret Value</th><th style="width:14%">Created</th></tr></thead>
          <tbody>
            <tr><td>OpenAI Production Key</td><td><span class="pill">prod</span></td><td class="mono">${S('openai', g.openai())}</td><td class="muted">2 days ago</td></tr>
            <tr><td>Anthropic Fallback Key</td><td><span class="pill">prod</span></td><td class="mono">${S('anthropic', g.anthropic())}</td><td class="muted">5 days ago</td></tr>
            <tr><td>Google Maps API Key</td><td><span class="pill">web</span></td><td class="mono">${S('google', g.google())}</td><td class="muted">12 days ago</td></tr>
            <tr><td>Internal Signing Token</td><td><span class="pill">ops</span></td><td class="mono">${S('token', g.token(34))}</td><td class="muted">1 month ago</td></tr>
          </tbody>
        </table>
      </div>`,
    }),
  })

  // 24. Light web dashboard: Stripe-style developer keys page
  add({
    name: 'dashboard-stripe-keys-light',
    situation: 'Light web dashboard showing billing live secret and webhook keys',
    listed: true,
    theme: THEMES.light,
    px: 15,
    scale: 1.5,
    res: 'qhd',
    html: dashboardHtml({
      t: THEMES.light,
      px: 15,
      brand: 'Linden Pay',
      heading: 'Developers — API keys',
      sub: 'Live mode · Real money transactions',
      content: `
      <div class="card">
        <div class="bold" style="margin-bottom:8px;">Standard keys</div>
        <table>
          <thead><tr><th style="width:26%">Name</th><th style="width:56%">Token</th><th style="width:18%">Last used</th></tr></thead>
          <tbody>
            <tr><td>Publishable key</td><td class="mono muted">publishable_acorn_web_public</td><td class="muted">Just now</td></tr>
            <tr><td>Secret key</td><td class="mono">${S('stripe', g.stripe())}</td><td class="muted">1 min ago</td></tr>
            <tr><td>Restricted key (CI)</td><td class="mono">${S('stripe', g.stripeRestricted())}</td><td class="muted">4 hours ago</td></tr>
          </tbody>
        </table>
      </div>
      <div class="card">
        <div class="bold" style="margin-bottom:8px;">Webhook signing secret</div>
        <div class="codebox">${S('stripe', g.stripeWebhook())}</div>
      </div>`,
    }),
  })

  // 25. Dark cloud console: IAM access key created modal
  add({
    name: 'dashboard-iam-access-key-dark',
    situation: 'Dark cloud console showing newly created AWS IAM access key and secret',
    listed: true,
    theme: THEMES.dark,
    px: 16,
    scale: 1,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.dark,
      px: 16,
      brand: 'Cedar Cloud IAM',
      nav: ['Users', 'Roles', 'Access Keys', 'Policies'],
      activeNav: 2,
      heading: 'Retrieve access keys',
      sub: 'Save the secret access key now. You will not be able to view it again.',
      content: `
      <div class="card">
        <div class="muted" style="margin-bottom:4px;">Access key ID</div>
        <div class="codebox" style="margin-bottom:14px;">${S('aws_id', g.awsId())}</div>
        <div class="muted" style="margin-bottom:4px;">Secret access key</div>
        <div class="codebox" style="margin-bottom:14px;">${S('aws_secret', g.awsSecret())}</div>
        <div class="muted" style="margin-bottom:4px;">Session token</div>
        <div class="codebox">${S('token', g.token(48))}</div>
      </div>`,
    }),
  })

  // 26. Light web dashboard: CI/CD environment variables table (revealed)
  add({
    name: 'dashboard-ci-env-vars-light',
    situation: 'Light CI/CD dashboard showing revealed environment variable table',
    listed: true,
    theme: THEMES.light,
    px: 14,
    scale: 2,
    res: 'uhd',
    html: dashboardHtml({
      t: THEMES.light,
      px: 14,
      brand: 'Quartz Deploy',
      nav: ['Projects', 'Deployments', 'Environment Variables', 'Logs'],
      activeNav: 2,
      heading: 'Environment Variables',
      sub: 'acorn-web · Production',
      content: `
      <div class="card">
        <table>
          <thead><tr><th style="width:28%">Key</th><th style="width:54%">Value</th><th style="width:18%">Target</th></tr></thead>
          <tbody>
            <tr><td class="mono">NEXT_PUBLIC_SITE_URL</td><td class="mono muted">https://acorn.example</td><td>All</td></tr>
            <tr><td class="mono">GITHUB_TOKEN</td><td class="mono">${S('github', g.github())}</td><td>Production</td></tr>
            <tr><td class="mono">NPM_TOKEN</td><td class="mono">${S('npm', g.npm())}</td><td>Production</td></tr>
            <tr><td class="mono">SLACK_BOT_TOKEN</td><td class="mono">${S('slack', g.slackBot())}</td><td>Production</td></tr>
            <tr><td class="mono">WEBHOOK_SECRET</td><td class="mono">${S('token', g.hex(32))}</td><td>Preview</td></tr>
          </tbody>
        </table>
      </div>`,
    }),
  })

  // 27. Dark web dashboard: OAuth app client secret & webhook settings
  add({
    name: 'dashboard-oauth-app-dark',
    situation: 'Dark developer portal showing OAuth client secret and bot credentials',
    listed: true,
    theme: THEMES.dark,
    px: 15,
    scale: 1.25,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.dark,
      px: 15,
      brand: 'Pebble Developers',
      nav: ['My Apps', 'OAuth2', 'Bot', 'Webhooks'],
      activeNav: 1,
      heading: 'OAuth2 & Bot Credentials',
      sub: 'Application ID: 984120334918274',
      content: `
      <div class="card">
        <div class="muted">Client Secret</div>
        <div class="codebox" style="margin:6px 0 14px 0;">${S('token', g.token(38))}</div>
        <div class="muted">Bot Token</div>
        <div class="codebox" style="margin:6px 0 14px 0;">${S('discord', g.discord())}</div>
        <div class="muted">Slack App User Token</div>
        <div class="codebox" style="margin-top:6px;">${S('slack', g.slackUser())}</div>
      </div>`,
    }),
  })

  // 28. Light web dashboard: Database connection strings card
  add({
    name: 'dashboard-database-uri-light',
    situation: 'Light database dashboard showing connection strings and master password',
    listed: true,
    theme: THEMES.light,
    px: 15,
    scale: 1,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.light,
      px: 15,
      brand: 'CedarDB Cloud',
      nav: ['Clusters', 'Branches', 'Connection', 'Backups'],
      activeNav: 2,
      heading: 'Connection Details',
      sub: 'Primary cluster · eu-central-1',
      content: `
      <div class="card">
        <div class="bold" style="margin-bottom:6px;">Pooled connection string</div>
        <div class="codebox" style="margin-bottom:14px;">postgres://cedar_admin:${S('url_password', g.token(22))}@ep-pine-442.cedardb.internal:5432/main?sslmode=require</div>
        <div class="bold" style="margin-bottom:6px;">Direct connection string</div>
        <div class="codebox" style="margin-bottom:14px;">mysql://cedar_ro:${S('url_password', g.password(16))}@mysql-01.cedardb.internal:3306/analytics</div>
        <div class="bold" style="margin-bottom:6px;">Admin password</div>
        <div class="codebox">${S('password', g.password(18))}</div>
      </div>`,
    }),
  })

  // 29. Nord web dashboard: AI providers key management (18 px large)
  add({
    name: 'dashboard-ai-providers-nord-18px',
    situation: 'Nord themed web dashboard at 18 px showing AI provider keys',
    listed: true,
    theme: THEMES.nord,
    px: 18,
    scale: 1,
    res: 'qhd',
    html: dashboardHtml({
      t: THEMES.nord,
      px: 18,
      brand: 'Gateway Studio',
      nav: ['Models', 'Providers', 'Usage', 'Billing'],
      activeNav: 1,
      heading: 'Provider API Keys',
      sub: 'Stored encrypted at rest',
      content: `
      <div class="card">
        <div class="muted">OpenAI Key</div>
        <div class="codebox" style="margin:6px 0 14px 0;">${S('openai', g.openai())}</div>
        <div class="muted">Anthropic Key</div>
        <div class="codebox" style="margin:6px 0 14px 0;">${S('anthropic', g.anthropic())}</div>
        <div class="muted">Google AI Key</div>
        <div class="codebox" style="margin-top:6px;">${S('google', g.google())}</div>
      </div>`,
    }),
  })

  // 30. Solarized light dashboard: Integrations table (label far from value)
  add({
    name: 'dashboard-integrations-wide-gap-solarized',
    situation: 'Solarized light table with a wide column gap between label and secret value',
    listed: true,
    theme: THEMES.solarizedLight,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.solarizedLight,
      px: 14,
      brand: 'Northwind Ops',
      heading: 'Service Credentials',
      content: `
      <div class="card">
        <table>
          <thead><tr><th style="width:22%">Setting</th><th style="width:26%">Environment</th><th style="width:52%">Current Value</th></tr></thead>
          <tbody>
            <tr><td>SMTP Password</td><td class="muted">Production (eu-west)</td><td class="mono">${S('password', g.password(16))}</td></tr>
            <tr><td>Deploy Token</td><td class="muted">Production (eu-west)</td><td class="mono">${S('token', g.token(30))}</td></tr>
            <tr><td>Webhook Secret</td><td class="muted">Staging (us-east)</td><td class="mono">${S('stripe', g.stripeWebhook())}</td></tr>
            <tr><td>Bearer Token</td><td class="muted">Internal gateway</td><td class="mono">${S('jwt', g.jwt())}</td></tr>
          </tbody>
        </table>
      </div>`,
    }),
  })

  // 31. Dark dashboard: S3 / object storage keys + endpoint
  add({
    name: 'dashboard-object-storage-dark',
    situation: 'Dark storage console showing S3 access key, secret key and presign token',
    listed: true,
    theme: THEMES.dark,
    px: 14,
    scale: 1.5,
    res: 'uhd',
    html: dashboardHtml({
      t: THEMES.dark,
      px: 14,
      brand: 'BucketStore',
      nav: ['Buckets', 'Keys', 'Lifecycle'],
      activeNav: 1,
      heading: 'S3 Credentials',
      content: `
      <div class="card">
        <table>
          <tbody>
            <tr><td style="width:28%" class="muted">Endpoint</td><td class="mono">https://s3.eu-west-1.bucketstore.internal</td></tr>
            <tr><td class="muted">Access Key</td><td class="mono">${S('aws_id', g.awsId())}</td></tr>
            <tr><td class="muted">Secret Key</td><td class="mono">${S('aws_secret', g.awsSecret())}</td></tr>
            <tr><td class="muted">Signing Passphrase</td><td class="mono">${S('password', g.password(20))}</td></tr>
          </tbody>
        </table>
      </div>`,
    }),
  })

  // 32. Light dashboard: Personal access tokens page (GitHub + npm)
  add({
    name: 'dashboard-pat-reveal-light',
    situation: 'Light developer dashboard displaying newly generated personal access tokens',
    listed: true,
    theme: THEMES.light,
    px: 16,
    scale: 1,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.light,
      px: 16,
      brand: 'Forge Settings',
      nav: ['Profile', 'SSH Keys', 'Tokens', 'Sessions'],
      activeNav: 2,
      heading: 'Personal Access Tokens',
      sub: 'Copy these tokens now before leaving the page.',
      content: `
      <div class="card">
        <div class="bold" style="margin-bottom:6px;">Fine-grained repository token</div>
        <div class="codebox" style="margin-bottom:14px;">${S('github', g.githubPat())}</div>
        <div class="bold" style="margin-bottom:6px;">Package publish token</div>
        <div class="codebox" style="margin-bottom:14px;">${S('npm', g.npm())}</div>
        <div class="bold" style="margin-bottom:6px;">Classic automation token</div>
        <div class="codebox">${S('github', g.github())}</div>
      </div>`,
    }),
  })

  // 33. Dark dashboard at 12 px: compact multi-row secrets audit table
  add({
    name: 'dashboard-compact-12px-audit-dark',
    situation: 'Compact 12 px dark dashboard table listing six service credentials',
    listed: true,
    theme: THEMES.dark,
    px: 12,
    scale: 1,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.dark,
      px: 12,
      brand: 'Vault View',
      heading: 'Active Secret Inventory',
      content: `
      <div class="card">
        <table>
          <thead><tr><th style="width:22%">Name</th><th style="width:14%">Owner</th><th style="width:64%">Value</th></tr></thead>
          <tbody>
            <tr><td>OPENAI_API_KEY</td><td class="muted">ml-team</td><td class="mono">${S('openai', g.openai())}</td></tr>
            <tr><td>STRIPE_SECRET</td><td class="muted">billing</td><td class="mono">${S('stripe', g.stripe())}</td></tr>
            <tr><td>AWS_KEY_ID</td><td class="muted">infra</td><td class="mono">${S('aws_id', g.awsId())}</td></tr>
            <tr><td>AWS_SECRET</td><td class="muted">infra</td><td class="mono">${S('aws_secret', g.awsSecret())}</td></tr>
            <tr><td>SLACK_TOKEN</td><td class="muted">ops</td><td class="mono">${S('slack', g.slackBot())}</td></tr>
            <tr><td>API_SECRET_TOKEN</td><td class="muted">core</td><td class="mono">${S('token', g.token(34))}</td></tr>
          </tbody>
        </table>
      </div>`,
    }),
  })

  // 34. Light dashboard: JWT inspector & session debugger
  add({
    name: 'dashboard-jwt-debugger-light',
    situation: 'Light web debugger showing decoded JWT token and signing secret',
    listed: true,
    theme: THEMES.light,
    px: 14,
    scale: 1.25,
    res: 'qhd',
    html: dashboardHtml({
      t: THEMES.light,
      px: 14,
      brand: 'Token Inspector',
      nav: ['JWT Debugger', 'Keys', 'Logs'],
      activeNav: 0,
      heading: 'Active Session Token',
      content: `
      <div class="card">
        <div class="bold" style="margin-bottom:6px;">Encoded JWT</div>
        <div class="codebox" style="margin-bottom:14px;">${S('jwt', g.jwt())}</div>
        <div class="bold" style="margin-bottom:6px;">HMAC Signing Secret</div>
        <div class="codebox" style="margin-bottom:14px;">${S('token', g.token(40))}</div>
        <div class="bold" style="margin-bottom:6px;">Refresh Token</div>
        <div class="codebox">${S('token', g.token(36))}</div>
      </div>`,
    }),
  })

  // 35. Light Jupyter notebook: data pipeline with API keys in code & output
  add({
    name: 'notebook-light-pipeline-keys',
    situation: 'Light Jupyter notebook with API keys in Python cells and printed output',
    listed: true,
    theme: THEMES.light,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: notebookHtml({
      t: THEMES.light,
      px: 14,
      title: 'fetch_metrics.ipynb',
      cells: [
        { md: '<span class="bold">1. Configure API clients</span> — quick test run against staging.' },
        {
          n: 1,
          code:
            `import os\n` +
            `os.environ["OPENAI_API_KEY"] = "${S('openai', g.openai())}"\n` +
            `os.environ["ANTHROPIC_API_KEY"] = "${S('anthropic', g.anthropic())}"`,
        },
        {
          n: 2,
          code: 'print({"google": google_key, "db": db_url})',
          out:
            `{'google': '${S('google', g.google())}',\n` +
            ` 'db': 'postgres://analyst:${S('url_password', g.token(18))}@dw.internal:5432/metrics'}`,
        },
      ],
    }),
  })

  // 36. Dark Jupyter notebook: auth debugging with JWT and AWS keys
  add({
    name: 'notebook-dark-aws-and-jwt',
    situation: 'Dark Jupyter notebook printing AWS credentials and bearer token',
    listed: true,
    theme: THEMES.dark,
    px: 15,
    scale: 1.5,
    res: 'qhd',
    html: notebookHtml({
      t: THEMES.dark,
      px: 15,
      title: 's3_smoke_check.ipynb',
      cells: [
        {
          n: 1,
          code:
            `aws_id = "${S('aws_id', g.awsId())}"\n` +
            `aws_secret = "${S('aws_secret', g.awsSecret())}"\n` +
            'client = make_s3(aws_id, aws_secret)',
        },
        {
          n: 2,
          code: 'token = fetch_service_jwt(); print(token)',
          out: S('jwt', g.jwt()),
        },
      ],
    }),
  })

  // 37. Dark team chat with pasted .env code block
  add({
    name: 'chat-dark-pasted-env-snippet',
    situation: 'Dark team chat where a teammate pasted staging credentials in a code block',
    listed: true,
    theme: THEMES.dark,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: chatHtml({
      t: THEMES.dark,
      px: 14,
      channel: '#deploy-ops',
      messages: [
        { who: 'finn', at: '10:14', html: 'Staging deploy is failing with 401 on the webhook route.' },
        {
          who: 'mara',
          at: '10:15',
          html:
            'Here is the updated block for staging, rotate after testing:' +
            `<pre>STRIPE_SECRET_KEY=${S('stripe', g.stripe())}\n` +
            `STRIPE_WEBHOOK_SECRET=${S('stripe', g.stripeWebhook())}\n` +
            `ADMIN_PASSWORD=${S('password', g.password(16))}</pre>`,
        },
        { who: 'finn', at: '10:16', html: 'Thanks, testing it now.' },
      ],
    }),
  })

  // 38. Light AI coding chat debugging curl with keys
  add({
    name: 'chat-light-ai-debug-curl',
    situation: 'Light assistant chat showing a curl command with live API tokens',
    listed: true,
    theme: THEMES.light,
    px: 15,
    scale: 1.25,
    res: 'fhd',
    html: chatHtml({
      t: THEMES.light,
      px: 15,
      channel: '#assistant',
      messages: [
        {
          who: 'developer',
          at: '14:22',
          html:
            'Why does this request return 403?' +
            `<pre>curl https://api.github.com/repos/acorn/core/releases \\\n` +
            `  -H "Authorization: Bearer ${S('github', g.github())}"</pre>`,
        },
        {
          who: 'assistant',
          at: '14:22',
          html:
            'Your token looks scoped to packages only. Also check the Slack alert header:' +
            `<pre>SLACK_BOT_TOKEN=${S('slack', g.slackBot())}\n` +
            `NPM_TOKEN=${S('npm', g.npm())}</pre>`,
        },
      ],
    }),
  })

  // 39. Dracula team chat: incident channel with DB URL & Discord token
  add({
    name: 'chat-dracula-incident-credentials',
    situation: 'Dracula themed incident chat sharing a connection URL and bot token',
    listed: true,
    theme: THEMES.dracula,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: chatHtml({
      t: THEMES.dracula,
      px: 14,
      channel: '#incidents',
      messages: [
        {
          who: 'priya',
          at: '19:41',
          html:
            'Replica connection URI for read-only diagnostics: ' +
            `<code>postgres://diag:${S('url_password', g.token(18))}@ro-replica.internal:5432/app</code>`,
        },
        {
          who: 'tomas',
          at: '19:43',
          html:
            'And the alert bot token if we need to restart the notifier:' +
            `<pre>DISCORD_BOT_TOKEN=${S('discord', g.discord())}\n` +
            `PAGER_API_KEY=${S('token', g.token(30))}</pre>`,
        },
      ],
    }),
  })

  // 40. Dark split editor + side chat pane
  add({
    name: 'editor-with-chat-split-dark',
    situation: 'Dark split screen with editor on the left and chat snippet on the right',
    listed: true,
    theme: THEMES.dark,
    px: 13,
    scale: 1,
    res: 'qhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 13,
      wrap: true,
      tabs: ['worker.ts'],
      lines: [
        'export const config = {',
        `  openai: "${S('openai', g.openai())}",`,
        `  google: "${S('google', g.google())}",`,
        '  timeoutMs: 15000,',
        '};',
      ],
      rightPane: {
        title: 'Chat — #release',
        lines: [
          'mara: use this npm token for the dry run',
          `NPM_TOKEN=${S('npm', g.npm())}`,
          `API_SECRET=${S('token', g.token(28))}`,
        ],
      },
    }),
  })

  // 41. Light docs page (proportional sans) with inline secrets & code block
  add({
    name: 'docs-light-proportional-runbook',
    situation: 'Light documentation page in proportional sans-serif font with inline credentials',
    listed: true,
    theme: THEMES.light,
    px: 16,
    scale: 1,
    res: 'fhd',
    html: docsHtml({
      t: THEMES.light,
      px: 16,
      title: 'Staging Smoke Setup',
      content: `
      <p>Before running the smoke suite locally, export the staging gateway credentials in your shell.</p>
      <p>The staging bearer token is <code>${S('jwt', g.jwt())}</code> and the webhook secret is <code>${S('stripe', g.stripeWebhook())}</code>.</p>
      <h2>Quick export</h2>
      <pre>export ANTHROPIC_API_KEY=${S('anthropic', g.anthropic())}
export DB_PASSWORD=${S('password', g.password(16))}</pre>`,
    }),
  })

  // 42. Dark docs page (serif body + mono table) with staging credentials
  add({
    name: 'docs-dark-serif-wiki-table',
    situation: 'Dark wiki page with serif body text and a credentials table',
    listed: true,
    theme: THEMES.dark,
    px: 16,
    scale: 1.5,
    res: 'uhd',
    html: docsHtml({
      t: THEMES.dark,
      px: 16,
      font: SERIF,
      title: 'Internal Sandbox Accounts',
      content: `
      <p>Use these sandbox credentials when testing third-party webhooks from a local checkout.</p>
      <table>
        <thead><tr><th style="width:28%">Service</th><th style="width:72%">Credential</th></tr></thead>
        <tbody>
          <tr><td>GitHub Bot Token</td><td class="mono">${S('github', g.github())}</td></tr>
          <tr><td>Slack Bot Token</td><td class="mono">${S('slack', g.slackBot())}</td></tr>
          <tr><td>Sandbox Password</td><td class="mono">${S('password', g.password(16))}</td></tr>
        </tbody>
      </table>`,
    }),
  })

  // 43. Light docs page: API migration guide at 17 px
  add({
    name: 'docs-light-17px-api-guide',
    situation: 'Light API documentation at 17 px showing example curl and key values',
    listed: true,
    theme: THEMES.light,
    px: 17,
    scale: 1,
    res: 'qhd',
    html: docsHtml({
      t: THEMES.light,
      px: 17,
      title: 'Authenticating Requests',
      content: `
      <p>Pass your API key in the Authorization header on every request to the gateway.</p>
      <pre>Authorization: Bearer ${S('openai', g.openai())}
X-Backup-Key: ${S('google', g.google())}</pre>
      <p>For legacy clients using basic auth, pass the service URI directly:</p>
      <pre>https://sync_agent:${S('url_password', g.token(20))}@ingest.pebble.internal/v1</pre>`,
    }),
  })

  // 44. Solarized light docs page: embedded YAML & release checklist
  add({
    name: 'docs-solarized-light-release-notes',
    situation: 'Solarized light release checklist with embedded YAML and registry tokens',
    listed: true,
    theme: THEMES.solarizedLight,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: docsHtml({
      t: THEMES.solarizedLight,
      px: 14,
      title: 'Release Signing Checklist',
      content: `
      <p>Verify the signing config below before tagging a beta build.</p>
      <pre>signing:
  aws_access_key_id: ${S('aws_id', g.awsId())}
  aws_secret_access_key: ${S('aws_secret', g.awsSecret())}
  npm_token: ${S('npm', g.npm())}</pre>
      <p>Service credential fallback: <code>CREDENTIAL=${S('token', g.token(30))}</code></p>`,
    }),
  })

  // 45. Dark editor: OCR-tricky 0/O/1/l/I characters in keys
  add({
    name: 'editor-ocr-tricky-glyphs-dark',
    situation: 'Dark editor with secrets dense in 0, O, 1, l, and I characters',
    listed: true,
    theme: THEMES.dark,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 14,
      tabs: ['keys.env'],
      lines: [
        `OPENAI_API_KEY=${S('openai', ['sk', 'proj'].join('-') + '-' + g.trickyMixed(44))}`,
        `STRIPE_KEY=${S('stripe', ['sk', 'live'].join('_') + '_51' + g.trickyMixed(36))}`,
        `GITHUB_TOKEN=${S('github', ['gh', 'p'].join('') + '_' + g.trickyMixed(36))}`,
        `API_SECRET=${S('token', g.trickyMixed(32))}`,
        `DB_PASSWORD=${S('password', 'O0l1I' + g.password(12))}`,
      ],
    }),
  })

  // 46. Light editor: OCR-tricky glyphs in proportional & mono mix
  add({
    name: 'dashboard-ocr-tricky-glyphs-light',
    situation: 'Light dashboard table with keys rich in O/0 and l/1/I glyphs',
    listed: true,
    theme: THEMES.light,
    px: 13,
    scale: 1.5,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.light,
      px: 13,
      heading: 'Rotated Credentials',
      content: `
      <div class="card">
        <table>
          <tbody>
            <tr><td style="width:26%">Anthropic Key</td><td class="mono">${S('anthropic', ['sk', 'ant', 'api03'].join('-') + '-' + g.trickyMixed(48))}</td></tr>
            <tr><td>Google API Key</td><td class="mono">${S('google', ['AI', 'za', 'Sy'].join('') + g.trickyMixed(33))}</td></tr>
            <tr><td>Slack Bot Token</td><td class="mono">${S('slack', ['xo', 'xb'].join('') + '-' + kit.pick(DIG, 12) + '-' + kit.pick(DIG, 12) + '-' + g.trickyMixed(24))}</td></tr>
            <tr><td>Master Token</td><td class="mono">${S('token', g.trickyMixed(34))}</td></tr>
          </tbody>
        </table>
      </div>`,
    }),
  })

  // 47. Dark scratchpad: standalone high-entropy random strings (rule 3 only, no labels)
  add({
    name: 'editor-standalone-high-entropy-dark',
    situation: 'Dark scratchpad with standalone mixed-case high-entropy tokens and no telling labels',
    listed: true,
    theme: THEMES.dark,
    px: 15,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 15,
      sidebar: false,
      tabs: ['scratch.txt'],
      lines: [
        'Notes from setup call:',
        '',
        S('high_entropy', g.token(28)),
        S('high_entropy', g.token(36)),
        S('high_entropy', g.token(44)),
        '',
        'Check latency after deploy.',
      ],
    }),
  })

  // 48. Light JSON service account file with PEM private key + API tokens
  add({
    name: 'editor-service-account-json-light',
    situation: 'Light editor showing a cloud service account JSON with inline PEM private key',
    listed: true,
    theme: THEMES.light,
    px: 13,
    scale: 1,
    res: 'qhd',
    html: editorHtml({
      t: THEMES.light,
      px: 13,
      wrap: true,
      tabs: ['service-account.json'],
      lines: [
        '{',
        '  "type": "service_account",',
        '  "project_id": "acorn-analytics-prod",',
        '  "private_key_id": "9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d",',
        `  "private_key": "${S('private_key', g.privateKey(2).replace(/\n/g, '\\n'))}",`,
        '  "client_id": "109847261524398172635",',
        `  "api_key": "${S('google', g.google())}",`,
        `  "bootstrap_token": "${S('token', g.token(32))}"`,
        '}',
      ],
    }),
  })

  // 49. Forest editor at 18 px on 4K scale 1.5
  add({
    name: 'editor-forest-18px-4k-scaled',
    situation: 'Dark green editor at 18 px on 4K at 1.5x scale with four secrets',
    listed: true,
    theme: THEMES.forest,
    px: 18,
    scale: 1.5,
    res: 'uhd',
    html: editorHtml({
      t: THEMES.forest,
      px: 18,
      tabs: ['secrets.env'],
      lines: [
        `OPENAI_API_KEY=${S('openai', g.openai())}`,
        `GITHUB_TOKEN=${S('github', g.github())}`,
        `STRIPE_WEBHOOK_SECRET=${S('stripe', g.stripeWebhook())}`,
        `SERVICE_PASS=${S('password', g.password(16))}`,
      ],
    }),
  })

  // 50. Dark editor at 10 px showing short telling-name values (>=6 chars) & mixed rules
  add({
    name: 'editor-short-telling-values-10px-dark',
    situation: 'Dark editor at 10 px showing telling-name secrets down to 6–8 characters',
    listed: true,
    theme: THEMES.dark,
    px: 10,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 10,
      tabs: ['legacy.ini'],
      lines: [
        '[auth]',
        `password = ${S('password', g.mixed(8))}`,
        `pass = ${S('password', g.mixed(7))}`,
        `api_key = ${S('api_key', g.mixed(10))}`,
        `secret = ${S('token', g.hex(16))}`,
        `bearer = ${S('bearer', g.token(26))}`,
        `credential = ${S('token', g.mixed(14))}`,
      ],
    }),
  })

  // =========================================================================
  // PART 2: 20 NO-SECRET RISKY SCREENS (listed: false, 0 <b> tags)
  // =========================================================================

  // 51. Git commit log (40-char hex SHA-1)
  add({
    name: 'risky-git-log-commit-hashes',
    situation: 'Dark terminal showing git log with full 40-character commit hashes',
    listed: false,
    theme: THEMES.dark,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.dark,
      px: 14,
      blocks: [
        '$ git log -n 6',
        `<span class="yellow">commit ${g.hex(40)}</span>`,
        'Author: Builder One',
        'Date:   Tue Dec 22 18:10:02 2026 +0000',
        '    refactor(audio): reuse ring buffer across reconnects',
        '',
        `<span class="yellow">commit ${g.hex(40)}</span>`,
        'Author: Builder Two',
        'Date:   Tue Dec 22 17:42:19 2026 +0000',
        '    fix(preview): clamp viewport scale on fractional monitors',
        '',
        `<span class="yellow">commit ${g.hex(40)}</span>`,
        'Author: Builder One',
        'Date:   Tue Dec 22 15:08:44 2026 +0000',
        '    test(core): add parser cases for empty headers',
      ],
    }),
  })

  // 52. SHA256SUMS release checksums
  add({
    name: 'risky-sha256-checksums-terminal',
    situation: 'Light terminal showing SHA-256 release artifact checksums',
    listed: false,
    theme: THEMES.light,
    px: 13,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.light,
      px: 13,
      blocks: [
        '$ sha256sum dist/*',
        `${g.hex(64)}  dist/acorn-1.8.0-linux-x64.tar.gz`,
        `${g.hex(64)}  dist/acorn-1.8.0-darwin-arm64.dmg`,
        `${g.hex(64)}  dist/acorn-1.8.0-win32-x64.exe`,
        `${g.hex(64)}  dist/acorn-1.8.0-symbols.zip`,
        `${g.hex(64)}  dist/acorn-1.8.0-sbom.json`,
      ],
    }),
  })

  // 53. Lockfile with integrity hashes
  add({
    name: 'risky-pnpm-lockfile-integrity',
    situation: 'Dark editor showing pnpm-lock.yaml with sha512 integrity strings',
    listed: false,
    theme: THEMES.dark,
    px: 13,
    scale: 1.25,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 13,
      tabs: ['pnpm-lock.yaml'],
      lines: [
        'lockfileVersion: "9.0"',
        'packages:',
        '  acorn-parser@4.2.1:',
        `    resolution: {integrity: sha512-${g.b64Noise(86)}==}`,
        '    engines: {node: ">=18"}',
        '  linden-http@2.9.0:',
        `    resolution: {integrity: sha512-${g.b64Noise(86)}==}`,
        '  quartz-fmt@1.4.3:',
        `    resolution: {integrity: sha512-${g.b64Noise(86)}==}`,
        '  pebble-dom@0.11.2:',
        `    resolution: {integrity: sha512-${g.b64Noise(86)}==}`,
      ],
    }),
  })

  // 54. Minified JavaScript bundle
  add({
    name: 'risky-minified-js-bundle',
    situation: 'Dark editor showing minified JavaScript code with no secrets',
    listed: false,
    theme: THEMES.dark,
    px: 12,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 12,
      wrap: true,
      tabs: ['vendor.bundle.min.js'],
      lines: [
        '!function(e,t){"use strict";function n(e,t){for(var n=0;n<t.length;n++){var r=t[n];r.enumerable=r.enumerable||!1,r.configurable=!0,"value"in r&&(r.writable=!0),Object.defineProperty(e,r.key,r)}}',
        'var r=Object.prototype.hasOwnProperty,o=function(e,t){return r.call(e,t)},i=function(e){return null!=e&&"object"==typeof e&&!Array.isArray(e)};',
        'function a(e,t,n){var r=e.length,o=Math.max(0,Math.min(t,r)),i=Math.max(o,Math.min(n,r));return e.slice(o,i)}',
        'function s(e){for(var t=new Map,n=0;n<e.length;n++){var r=e[n];t.set(r.id,{label:r.name,count:r.items.length,active:Boolean(r.enabled)})}return t}',
        'e.createStore=function(e,t){var n=e,r=new Set;return{getState:function(){return n},setState:function(e){n="function"==typeof e?e(n):Object.assign({},n,e),r.forEach(function(e){e(n)})},subscribe:function(e){return r.add(e),function(){r.delete(e)}}}};',
        '}(globalThis,window);',
      ],
    }),
  })

  // 55. UUID table in light dashboard
  add({
    name: 'risky-uuid-table-light',
    situation: 'Light dashboard table full of UUID identifiers',
    listed: false,
    theme: THEMES.light,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.light,
      px: 14,
      heading: 'Active Sessions',
      content: `
      <div class="card">
        <table>
          <thead><tr><th>Session ID</th><th>Workspace ID</th><th>Correlation ID</th><th>Status</th></tr></thead>
          <tbody>
            <tr><td class="mono">${g.uuid()}</td><td class="mono">${g.uuid()}</td><td class="mono">${g.uuid()}</td><td><span class="pill">active</span></td></tr>
            <tr><td class="mono">${g.uuid()}</td><td class="mono">${g.uuid()}</td><td class="mono">${g.uuid()}</td><td><span class="pill">active</span></td></tr>
            <tr><td class="mono">${g.uuid()}</td><td class="mono">${g.uuid()}</td><td class="mono">${g.uuid()}</td><td><span class="pill">idle</span></td></tr>
            <tr><td class="mono">${g.uuid()}</td><td class="mono">${g.uuid()}</td><td class="mono">${g.uuid()}</td><td><span class="pill">closed</span></td></tr>
          </tbody>
        </table>
      </div>`,
    }),
  })

  // 56. .env.example with placeholders only
  add({
    name: 'risky-dotenv-example-placeholders',
    situation: 'Dark editor showing .env.example filled with placeholder text only',
    listed: false,
    theme: THEMES.dark,
    px: 15,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 15,
      tabs: ['.env.example'],
      lines: [
        '# Copy this file to .env.local and fill in your values',
        'OPENAI_API_KEY=your-openai-key-here',
        'ANTHROPIC_API_KEY=your-anthropic-key-here',
        'STRIPE_SECRET_KEY=replace-with-your-key',
        'GITHUB_TOKEN=<your-github-token>',
        'DATABASE_URL=postgres://user:your-password@localhost:5432/mydb',
        'SESSION_SECRET=change-me-in-production',
        'WEBHOOK_SECRET=TODO',
      ],
    }),
  })

  // 57. TypeScript interfaces and process.env references
  add({
    name: 'risky-typescript-types-and-process-env',
    situation: 'Light editor showing TypeScript types and process.env reads with key/token names',
    listed: false,
    theme: THEMES.light,
    px: 14,
    scale: 1.5,
    res: 'qhd',
    html: editorHtml({
      t: THEMES.light,
      px: 14,
      tabs: ['auth-types.ts'],
      lines: [
        'export interface AuthConfig {',
        '  apiKey: string;',
        '  accessToken: string | null;',
        '  refreshToken?: string;',
        '  clientSecret: string;',
        '  password: string;',
        '  tokenTtlSeconds: number;',
        '}',
        '',
        'export function readConfig(): AuthConfig {',
        '  return {',
        '    apiKey: process.env.OPENAI_API_KEY ?? "",',
        '    accessToken: process.env.SERVICE_TOKEN ?? null,',
        '    clientSecret: process.env.CLIENT_SECRET ?? "",',
        '    password: process.env.DB_PASSWORD ?? "",',
        '    tokenTtlSeconds: 3600,',
        '  };',
        '}',
      ],
    }),
  })

  // 58. JSON settings with the words key, token, secret, password
  add({
    name: 'risky-settings-json-key-token-words',
    situation: 'Nord editor showing benign app settings whose names contain key, token, secret, and password',
    listed: false,
    theme: THEMES.nord,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.nord,
      px: 14,
      tabs: ['preferences.json'],
      lines: [
        '{',
        '  "maxTokens": 4096,',
        '  "tokenBudgetPerMinute": 120000,',
        '  "shortcutKey": "Cmd+Shift+K",',
        '  "keyRepeatDelayMs": 250,',
        '  "passwordMinLength": 12,',
        '  "requirePasswordOnWake": true,',
        '  "secretRotationDays": 90,',
        '  "csrfTokenHeader": "X-CSRF-Token",',
        '  "bearerScheme": "Bearer",',
        '  "keyStorageBackend": "system-keychain"',
        '}',
      ],
    }),
  })

  // 59. Long camelCase & PascalCase identifiers (no secrets)
  add({
    name: 'risky-long-camelcase-identifiers',
    situation: 'Light editor showing long Java and TypeScript camelCase class and function names',
    listed: false,
    theme: THEMES.light,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.light,
      px: 14,
      tabs: ['TokenProviderFactory.ts'],
      lines: [
        'export class DefaultAuthenticationTokenProviderFactoryImpl {',
        '  private readonly sessionRefreshTokenValidatorMiddleware = new Map();',
        '  private readonly credentialExpirationNotificationScheduler = null;',
        '',
        '  createSignedPayloadVerificationContextBuilder(options: Record<string, boolean>) {',
        '    const enableStrictAudienceValidationCheck = Boolean(options.strict);',
        '    const maximumAllowedClockSkewMilliseconds = 30000;',
        '    return {',
        '      enableStrictAudienceValidationCheck,',
        '      maximumAllowedClockSkewMilliseconds,',
        '      keyRotationBackgroundMaintenanceWorker: "idle",',
        '    };',
        '  }',
        '}',
      ],
    }),
  })

  // 60. Base64 image data URIs in CSS & HTML source
  add({
    name: 'risky-base64-image-data-uris',
    situation: 'Dark editor showing CSS and HTML containing base64-encoded PNG and SVG data URIs',
    listed: false,
    theme: THEMES.dark,
    px: 13,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 13,
      wrap: true,
      tabs: ['icons.css'],
      lines: [
        '.badge-check {',
        `  background-image: url("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQ${g.b64Noise(64)}");`,
        '  width: 16px;',
        '  height: 16px;',
        '}',
        '.spark-icon {',
        `  mask-image: url("data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5v${g.b64Noise(64)}");`,
        '}',
      ],
    }),
  })

  // 61. SVG paths and webpack hashed asset filenames
  add({
    name: 'risky-svg-paths-and-chunk-hashes',
    situation: 'Solarized dark editor showing SVG path coordinates and hashed bundle filenames',
    listed: false,
    theme: THEMES.solarizedDark,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.solarizedDark,
      px: 14,
      tabs: ['manifest.json'],
      lines: [
        '{',
        `  "main.js": "/assets/main.${g.hex(12)}.js",`,
        `  "vendor.js": "/assets/vendor.${g.hex(12)}.js",`,
        `  "styles.css": "/assets/styles.${g.hex(12)}.css",`,
        '  "logoPath": "M12.5 3.2C8.4 3.2 5.1 6.5 5.1 10.6c0 4.1 3.3 7.4 7.4 7.4s7.4-3.3 7.4-7.4"',
        '}',
      ],
    }),
  })

  // 62. OAuth2 OpenID discovery metadata (public endpoints & field names)
  add({
    name: 'risky-oidc-discovery-json',
    situation: 'Light editor showing public OpenID Connect discovery JSON',
    listed: false,
    theme: THEMES.light,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.light,
      px: 14,
      tabs: ['openid-configuration.json'],
      lines: [
        '{',
        '  "issuer": "https://auth.acorn.example",',
        '  "authorization_endpoint": "https://auth.acorn.example/oauth/authorize",',
        '  "token_endpoint": "https://auth.acorn.example/oauth/token",',
        '  "jwks_uri": "https://auth.acorn.example/.well-known/jwks.json",',
        '  "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],',
        '  "id_token_signing_alg_values_supported": ["RS256", "ES256"],',
        '  "scopes_supported": ["openid", "profile", "offline_access"]',
        '}',
      ],
    }),
  })

  // 63. Build & Nix store paths in dark terminal
  add({
    name: 'risky-build-log-store-paths',
    situation: 'Dark terminal showing Cargo and Nix build output with hashed paths',
    listed: false,
    theme: THEMES.dark,
    px: 13,
    scale: 1.5,
    res: 'uhd',
    html: terminalHtml({
      t: THEMES.dark,
      px: 13,
      blocks: [
        '$ cargo build --release',
        '   Compiling serde v1.0.219',
        '   Compiling tokio v1.44.1',
        '   Compiling acorn-core v0.14.0 (/home/builder/src/acorn/crates/core)',
        `   Linked /nix/store/${kit.pick(LOWER + DIG, 32)}-openssl-3.4.0/lib/libcrypto.so`,
        `   Artifact target/release/deps/libacorn_core-${g.hex(16)}.rlib`,
        '    Finished `release` profile [optimized] target(s) in 18.42s',
      ],
    }),
  })

  // 64. Kubernetes pod list and image digests
  add({
    name: 'risky-kubectl-pods-and-digests',
    situation: 'Gruvbox terminal showing kubectl get pods and container image digests',
    listed: false,
    theme: THEMES.gruvbox,
    px: 13,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.gruvbox,
      px: 13,
      blocks: [
        '$ kubectl get pods -n prod',
        'NAME                                READY   STATUS    RESTARTS   AGE',
        'api-gateway-7d9f8c6b54-k4m2p        1/1     Running   0          4d',
        'worker-queue-6c4b9a8d12-q9x7n       1/1     Running   0          4d',
        'metrics-agent-5f8e2a1c09-r2v6t      1/1     Running   1          9d',
        '',
        '$ kubectl describe pod api-gateway-7d9f8c6b54-k4m2p | grep Image',
        `Image ID: registry.internal/acorn/api@sha256:${g.hex(64)}`,
      ],
    }),
  })

  // 65. HTTP response headers and access log
  add({
    name: 'risky-http-access-logs-headers',
    situation: 'Light terminal showing HTTP response headers and ETag/CSP directives',
    listed: false,
    theme: THEMES.light,
    px: 13,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.light,
      px: 13,
      blocks: [
        '$ curl -I https://docs.pebble.example/guide',
        'HTTP/2 200',
        'content-type: text/html; charset=utf-8',
        `etag: "W/${g.hex(32)}"`,
        `x-request-id: ${g.uuid()}`,
        'cache-control: public, max-age=3600, stale-while-revalidate=60',
        "content-security-policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'",
        'strict-transport-security: max-age=63072000; includeSubDomains',
      ],
    }),
  })

  // 66. SQL migration schema with key/password column names
  add({
    name: 'risky-sql-migration-schema',
    situation: 'Dark editor showing SQL schema defining api_keys and password_hash columns',
    listed: false,
    theme: THEMES.dark,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 14,
      tabs: ['0042_auth_tables.sql'],
      lines: [
        'CREATE TABLE IF NOT EXISTS api_keys (',
        '  id UUID PRIMARY KEY,',
        '  workspace_id UUID NOT NULL,',
        '  key_prefix VARCHAR(12) NOT NULL,',
        '  key_hash CHAR(64) NOT NULL,',
        '  token_scope TEXT NOT NULL DEFAULT \'read\',',
        '  created_at TIMESTAMPTZ NOT NULL DEFAULT now()',
        ');',
        '',
        'ALTER TABLE users ADD COLUMN password_updated_at TIMESTAMPTZ;',
        'CREATE INDEX idx_api_keys_workspace_token ON api_keys (workspace_id, token_scope);',
      ],
    }),
  })

  // 67. Docs tutorial with env var references (no real values)
  add({
    name: 'risky-docs-env-var-tutorial',
    situation: 'Light documentation page showing environment variable lookups with no real secrets',
    listed: false,
    theme: THEMES.light,
    px: 16,
    scale: 1.25,
    res: 'fhd',
    html: docsHtml({
      t: THEMES.light,
      px: 16,
      title: 'Reading Environment Variables',
      content: `
      <p>Never commit credentials into source control. Read them from the environment at startup:</p>
      <pre>const openaiKey = process.env.OPENAI_API_KEY;
const stripeSecret = process.env.STRIPE_SECRET_KEY;
const dbPassword = os.environ["DATABASE_PASSWORD"];</pre>
      <p>In CI, map <code>${'${{ secrets.NPM_TOKEN }}'}</code> and <code>${'${{ secrets.GITHUB_TOKEN }}'}</code> inside your workflow step.</p>`,
    }),
  })

  // 68. Git diff on an auth helper module
  add({
    name: 'risky-git-diff-auth-module',
    situation: 'Dark terminal showing a git diff on a Rust token verification module',
    listed: false,
    theme: THEMES.dark,
    px: 14,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.dark,
      px: 14,
      blocks: [
        'diff --git a/src/auth.rs b/src/auth.rs',
        'index 84a2c11..9f0b3e2 100644',
        '--- a/src/auth.rs',
        '+++ b/src/auth.rs',
        '@@ -18,7 +18,9 @@ pub fn parse_bearer(header: &str) -> Option<&str> {',
        '     let token = header.strip_prefix("Bearer ")?.trim();',
        '-    (!token.is_empty()).then_some(token)',
        '+    let valid = token.len() >= 16 && !token.contains(char::is_whitespace);',
        '+    valid.then_some(token)',
        ' }',
        ' pub fn is_valid_password_length(password: &str) -> bool { password.chars().count() >= 12 }',
      ],
    }),
  })

  // 69. Analytics / order table in light dashboard
  add({
    name: 'risky-analytics-orders-table',
    situation: 'Light dashboard table showing order IDs, SKUs, timestamps, and totals',
    listed: false,
    theme: THEMES.light,
    px: 14,
    scale: 2,
    res: 'uhd',
    html: dashboardHtml({
      t: THEMES.light,
      px: 14,
      brand: 'Northwind Store',
      nav: ['Orders', 'Customers', 'Catalog', 'Reports'],
      activeNav: 0,
      heading: 'Recent Orders',
      content: `
      <div class="card">
        <table>
          <thead><tr><th>Order</th><th>SKU</th><th>Created</th><th>Amount</th><th>Status</th></tr></thead>
          <tbody>
            <tr><td class="mono">ORD-2026-009481</td><td class="mono">SKU-MIC-4800-BLK</td><td>2026-12-22 14:01</td><td>$149.00</td><td><span class="pill">paid</span></td></tr>
            <tr><td class="mono">ORD-2026-009482</td><td class="mono">SKU-CAM-2160-SLV</td><td>2026-12-22 14:19</td><td>$289.00</td><td><span class="pill">shipped</span></td></tr>
            <tr><td class="mono">ORD-2026-009483</td><td class="mono">SKU-ARM-0300-PRO</td><td>2026-12-22 14:44</td><td>$79.00</td><td><span class="pill">paid</span></td></tr>
          </tbody>
        </table>
      </div>`,
    }),
  })

  // 70. Markdown changelog mentioning keys, tokens, passwords
  add({
    name: 'risky-markdown-changelog-prose',
    situation: 'Solarized light docs page showing release notes mentioning tokens and passwords',
    listed: false,
    theme: THEMES.solarizedLight,
    px: 15,
    scale: 1,
    res: 'fhd',
    html: docsHtml({
      t: THEMES.solarizedLight,
      px: 15,
      title: 'Changelog v2.14.0',
      content: `
      <h2>Security &amp; Sign-in</h2>
      <p>Added automatic refresh token rotation when a session resumes after sleep. Expired API keys now show a clear banner in Settings.</p>
      <p>Fixed password validation when pasting trailing spaces into the login form. Commit <code>${g.hex(12)}</code> and <code>${g.hex(12)}</code>.</p>
      <h2>Performance</h2>
      <p>Reduced memory usage by 35% during long exports.</p>`,
    }),
  })

  // =========================================================================
  // PART 3: 10 KNOWN MISSES (listed: false, with <b data-k="..."> secrets)
  // =========================================================================

  // 71. Password inside an ordinary sentence in chat
  add({
    name: 'miss-password-inside-sentence',
    situation: 'Dark chat message with a password embedded in an ordinary sentence',
    listed: false,
    theme: THEMES.dark,
    px: 15,
    scale: 1,
    res: 'fhd',
    html: chatHtml({
      t: THEMES.dark,
      px: 15,
      channel: '#general',
      messages: [
        {
          who: 'finn',
          at: '11:04',
          html: `Hey, I reset the demo box before lunch and set it to ${S('password', 'copper-lantern-49')} for today.`,
        },
        {
          who: 'mara',
          at: '11:05',
          html: 'Got it, I will rotate it right after the call.',
        },
      ],
    }),
  })

  // 72. Standalone password on its own line in a blank scratchpad (no label)
  add({
    name: 'miss-standalone-passphrase-no-label',
    situation: 'Light scratchpad with a standalone passphrase and no telling label',
    listed: false,
    theme: THEMES.light,
    px: 16,
    scale: 1,
    res: 'fhd',
    html: doc({
      t: THEMES.light,
      px: 16,
      font: SANS,
      extraCss: '.pad { padding: 36px 44px; }',
      body: `<div class="pad">
        <div class="muted" style="margin-bottom:14px;">Scratchpad</div>
        <div style="margin-bottom:10px;">Call plumber at 3pm</div>
        <div style="margin-bottom:10px;">${S('password', 'velvet-river-maple')}</div>
        <div>Pick up oat milk</div>
      </div>`,
    }),
  })

  // 73. 12-word recovery phrase in backup modal
  add({
    name: 'miss-recovery-words-phrase',
    situation: 'Dark backup dialog showing a 12-word recovery phrase',
    listed: false,
    theme: THEMES.dark,
    px: 16,
    scale: 1,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.dark,
      px: 16,
      brand: 'Vault Backup',
      nav: ['Overview', 'Recovery', 'Devices'],
      activeNav: 1,
      heading: 'Write down your recovery phrase',
      sub: 'Keep these 12 words somewhere safe offline.',
      content: `
      <div class="card">
        <div class="codebox">${S('recovery_words', 'amber Harbor kettle timber velvet orbit canyon linen quartz meadow cedar lantern')}</div>
      </div>`,
    }),
  })

  // 74. 6-digit 2FA sign-in code
  add({
    name: 'miss-signin-otp-code',
    situation: 'Light authenticator popup showing a 6-digit sign-in code',
    listed: false,
    theme: THEMES.light,
    px: 16,
    scale: 1,
    res: 'fhd',
    html: doc({
      t: THEMES.light,
      px: 16,
      font: SANS,
      extraCss:
        '.center { display:flex; align-items:center; justify-content:center; height:100vh; } .box { width:360px; padding:24px; border:1px solid #d6dce5; border-radius:12px; background:#f6f8fa; } .otp { font-size:32px; letter-spacing:0.18em; margin:12px 0; }',
      body: `<div class="center"><div class="box">
        <div class="bold">Acorn Cloud — Two-factor code</div>
        <div class="otp mono">${S('signin_code', kit.pick(DIG, 3) + ' ' + kit.pick(DIG, 3))}</div>
        <div class="muted">Expires in 22 seconds</div>
      </div></div>`,
    }),
  })

  // 75. Key being typed mid-entry (too short to recognise yet)
  add({
    name: 'miss-key-mid-typing-partial',
    situation: 'Dark editor showing an API key mid-typing before enough characters exist',
    listed: false,
    theme: THEMES.dark,
    px: 15,
    scale: 1,
    res: 'fhd',
    html: editorHtml({
      t: THEMES.dark,
      px: 15,
      tabs: ['.env'],
      lines: [
        'NODE_ENV=development',
        `API_KEY=${S('partial_key', ['sk', 'p'].join('-') + kit.pick(LOWER, 1))}|`,
      ],
    }),
  })

  // 76. Very small 7 px text in zoomed-out terminal
  add({
    name: 'miss-very-small-7px-text',
    situation: 'Dark terminal zoomed way out to 7 px text',
    listed: false,
    theme: THEMES.dark,
    px: 7,
    scale: 1,
    res: 'fhd',
    html: terminalHtml({
      t: THEMES.dark,
      px: 7,
      blocks: [
        '$ cat .env',
        `OPENAI_API_KEY=${S('openai', g.openai())}`,
        `STRIPE_SECRET_KEY=${S('stripe', g.stripe())}`,
      ],
    }),
  })

  // 77. Blurred text
  add({
    name: 'miss-blurred-preview-card',
    situation: 'Dark dashboard card with Gaussian blur over a secret key',
    listed: false,
    theme: THEMES.dark,
    px: 15,
    scale: 1,
    res: 'fhd',
    html: doc({
      t: THEMES.dark,
      px: 15,
      font: MONO,
      extraCss:
        '.wrapbox { padding:48px; } .blur { filter: blur(2.8px); display:inline-block; padding:12px 16px; background:#181c24; border:1px solid #272d38; border-radius:8px; }',
      body: `<div class="wrapbox">
        <div class="sans muted" style="margin-bottom:10px;">Frosted preview</div>
        <div class="blur">OPENAI_API_KEY=${S('openai', g.openai())}</div>
      </div>`,
    }),
  })

  // 78. Text at an angle (rotated slide)
  add({
    name: 'miss-rotated-angled-text',
    situation: 'Light slide with text rotated at -20 degrees containing a secret',
    listed: false,
    theme: THEMES.light,
    px: 16,
    scale: 1,
    res: 'fhd',
    html: doc({
      t: THEMES.light,
      px: 16,
      font: MONO,
      extraCss:
        '.stage { display:flex; align-items:center; justify-content:center; height:100vh; } .tilted { transform: rotate(-20deg); padding:24px 30px; background:#f6f8fa; border:1px solid #d6dce5; border-radius:10px; }',
      body: `<div class="stage"><div class="tilted">
        <div>GITHUB_TOKEN=${S('github', g.github())}</div>
      </div></div>`,
    }),
  })

  // 79. Cursive / handwriting-style note
  add({
    name: 'miss-handwriting-cursive-note',
    situation: 'Warm paper note using cursive handwriting font with a secret',
    listed: false,
    theme: THEMES.solarizedLight,
    px: 22,
    scale: 1,
    res: 'fhd',
    html: doc({
      t: THEMES.solarizedLight,
      px: 22,
      font: HAND,
      extraCss: '.note { padding: 48px 56px; font-style: italic; transform: rotate(-4deg); }',
      body: `<div class="note">
        <div>Router login:</div>
        <div style="margin-top:8px;">${S('password', 'Meadow42!Lamp')}</div>
      </div>`,
    }),
  })

  // 80. Short 4-digit PIN and short recovery codes
  add({
    name: 'miss-short-pin-and-backup-codes',
    situation: 'Dark account card showing a 4-digit PIN and short numeric backup codes',
    listed: false,
    theme: THEMES.dark,
    px: 16,
    scale: 1,
    res: 'fhd',
    html: dashboardHtml({
      t: THEMES.dark,
      px: 16,
      brand: 'Account Security',
      nav: ['Sign-in', 'Backup Codes', 'Devices'],
      activeNav: 1,
      heading: 'Sign-in Codes',
      content: `
      <div class="card">
        <div class="muted" style="margin-bottom:6px;">Device unlock PIN</div>
        <div class="codebox" style="margin-bottom:14px;">${S('signin_code', kit.pick(DIG, 4))}</div>
        <div class="muted" style="margin-bottom:6px;">One-time backup codes</div>
        <div class="codebox">${S('signin_code', kit.pick(DIG, 4) + '-' + kit.pick(DIG, 4))}   ${S('signin_code', kit.pick(DIG, 4) + '-' + kit.pick(DIG, 4))}</div>
      </div>`,
    }),
  })

  return list
}

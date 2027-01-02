import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync } from 'node:fs'
import { homedir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const advisoryDatabaseUrl = 'https://github.com/RustSec/advisory-db.git'

// Informational "unmaintained" notices only, never a vulnerability. Each entry
// names the dependency that pulls it in and the day it was reviewed, so it can
// be dropped once that moves.
export const acceptedUnmaintainedAdvisories = [
  // zvariant, zbus_names and zvariant_derive were folded into zbus 6. They reach
  // us only through ashpd 0.13 (Linux screencast portal), which still depends on
  // zbus 5. Remove these once an ashpd release on zbus 6 is adopted.
  {
    id: 'RUSTSEC-2026-0370',
    crate: 'zvariant',
    via: 'ashpd 0.13 -> zbus 5',
    reviewed: '2026-10-21'
  },
  {
    id: 'RUSTSEC-2026-0371',
    crate: 'zbus_names',
    via: 'ashpd 0.13 -> zbus 5',
    reviewed: '2026-10-21'
  },
  {
    id: 'RUSTSEC-2026-0372',
    crate: 'zvariant_derive',
    via: 'ashpd 0.13 -> zbus 5',
    reviewed: '2026-10-21'
  },
  // chrono is marked unmaintained for every version, with no patched release
  // (chronotope/chrono#1768); the advisory suggests jiff or time. Zone rules
  // already use jiff. chrono is the backend's time type (100+ files) and also
  // comes in through rmcp and schemars, so moving off it is its own migration,
  // not an audit fix. Remove this once the backend (and rmcp, schemars) leave
  // chrono.
  {
    id: 'RUSTSEC-2026-0543',
    crate: 'chrono',
    via: 'videorc-backend, rmcp 3, schemars 1',
    reviewed: '2026-11-18'
  },
  // The GPUI app's (plan 260) UI stack pulls these in; none has a maintained
  // release to move to and gpui-pre 0.3.14 / gpui-base 0.11.0 pin them. Revisit
  // each on the next gpui-pre or gpui-base bump and drop the ones it no longer
  // brings.
  {
    id: 'RUSTSEC-2024-0384',
    crate: 'instant',
    via: 'gpui-base 0.11.0',
    reviewed: '2026-11-25'
  },
  {
    id: 'RUSTSEC-2024-0436',
    crate: 'paste',
    via: 'gpui-pre 0.3.14 -> image -> ravif -> rav1e',
    reviewed: '2026-11-25'
  },
  {
    id: 'RUSTSEC-2026-0206',
    crate: 'rustybuzz',
    via: 'gpui-pre 0.3.14 -> usvg',
    reviewed: '2026-11-25'
  },
  {
    id: 'RUSTSEC-2026-0192',
    crate: 'ttf-parser',
    via: 'gpui-pre 0.3.14 (direct, and through usvg, fontdb and rustybuzz)',
    reviewed: '2026-11-25'
  }
]

// Real vulnerabilities we accept for a while, each with a reason and a last day.
// After that day the entry no longer counts and the audit is red again, so an
// exception can't outlive its review.
export const acceptedVulnerabilities = [
  // Another program of the same user on a Linux desktop can send our app one
  // D-Bus message that cuts it off from the desktop's services (choosing a
  // screen, shortcuts, the keyring) until it is restarted; it can read nothing,
  // change nothing and run nothing. zbus is built into the Linux app only.
  // Both versions we use have the fix: 6.9.0 and 5.19.1. The advisory names only
  // 6.9.0 so far, so the audit still reports 5.19.1. Remove this once
  // https://github.com/rustsec/advisory-db/pull/3841 is merged.
  {
    id: 'RUSTSEC-2026-0724',
    crate: 'zbus',
    via: 'zbus 5.19.1 (ashpd 0.13, oo7 0.6, accesskit_unix 0.22, atspi 0.29)',
    reviewed: '2026-12-28',
    until: '2027-01-31'
  },
  // Same-user local session-bus DoS on Linux only (memory amplification, bus
  // disconnect on invalid messages, or Structure conversion panic); zero
  // macOS or Windows impact and no confidentiality or integrity impact.
  // Patched in zbus 5.19.2 and 6.10.0 (published 2026-12-29, still soaking
  // before the Cargo.lock bump in PR #3590). Remove once updated.
  {
    id: 'RUSTSEC-2026-0740',
    crate: 'zbus',
    via: 'zbus 5 (ashpd 0.13, oo7 0.6, accesskit_unix 0.22, atspi 0.29) and zbus 6.5 (notify-rust 4.19)',
    reviewed: '2026-12-30',
    until: '2027-01-31'
  },
  // Same-user local session-bus DoS on Linux only (Value signature memory
  // amplification or Structure conversion panic); zero macOS or Windows impact
  // and no confidentiality or integrity impact. Patched in zvariant 5.15.2
  // (published 2026-12-29, still soaking before the Cargo.lock bump in
  // PR #3590). Remove once updated.
  {
    id: 'RUSTSEC-2026-0741',
    crate: 'zvariant',
    via: 'zvariant 5.15.0 (zbus 5, oo7 0.6, atspi-common 0.13, accesskit_atspi_common 0.19)',
    reviewed: '2026-12-30',
    until: '2027-01-31'
  },
  // Another program of the same user on a Linux desktop could make a D-Bus
  // service of our app hang until it is restarted, if that service adds,
  // removes or looks up objects while it answers a call. Read in the code:
  // ours (hide_window.rs) and the accessibility one (accesskit_unix) don't.
  // Nothing can be read, changed or run, and zbus is built into the Linux app
  // only. Fixed in zbus 5.19.3 and 6.12.0 (published 2026-12-31). PR #3590
  // moves to them and removes this.
  {
    id: 'RUSTSEC-2026-0752',
    crate: 'zbus',
    via: 'zbus 5 (ashpd 0.13, oo7 0.6, accesskit_unix 0.22, atspi 0.29) and zbus 6.5 (notify-rust 4.19)',
    reviewed: '2027-01-01',
    until: '2027-01-31'
  }
]

/** The advisories the audit leaves out on `today` (YYYY-MM-DD, UTC). */
export function ignoredAdvisories(today = new Date().toISOString().slice(0, 10)) {
  return [
    ...acceptedUnmaintainedAdvisories,
    ...acceptedVulnerabilities.filter(({ until }) => today <= until)
  ].map(({ id }) => id)
}

export function rustAuditCommands({ databasePath, databaseExists, today }) {
  const refresh = databaseExists
    ? ['git', ['-C', databasePath, 'pull', '--ff-only', '--quiet']]
    : ['git', ['clone', '--quiet', advisoryDatabaseUrl, databasePath]]
  // --no-fetch also prevents cargo-audit from populating the crates.io index.
  // Hydrate every locked target first so fresh CI runners can check yanked crates.
  return [
    refresh,
    ['cargo', ['fetch', '--locked']],
    [
      'cargo',
      [
        'audit',
        '--db',
        databasePath,
        '--no-fetch',
        '--deny',
        'warnings',
        ...ignoredAdvisories(today).flatMap((id) => ['--ignore', id])
      ]
    ]
  ]
}

export function auditRustDependencies({
  databasePath = resolve(
    process.env.VIDEORC_RUSTSEC_ADVISORY_DB ??
      join(homedir(), '.cache', 'videorc', 'rustsec-advisory-db')
  ),
  run = execFileSync
} = {}) {
  const databaseExists = existsSync(join(databasePath, '.git'))
  if (!databaseExists && existsSync(databasePath)) {
    throw new Error(`RustSec advisory database path is not a Git repository: ${databasePath}`)
  }

  mkdirSync(dirname(databasePath), { recursive: true })
  for (const [command, args] of rustAuditCommands({ databasePath, databaseExists })) {
    run(command, args, { stdio: 'inherit' })
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  auditRustDependencies()
}

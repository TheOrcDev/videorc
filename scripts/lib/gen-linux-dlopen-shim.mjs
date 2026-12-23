#!/usr/bin/env node
// Plan 280 B5: generates a tiny static archive (.a) that lazily dlopen()s a
// Linux x86-64 shared library on first call (the same zero-DT_NEEDED pattern
// BtbN's FFmpeg builds use for libva / libdrm / libpulse). That lets our
// bundled Linux ffmpeg start cleanly even on headless machines without VA-API
// or PulseAudio installed, while still using real hardware VA-API and
// PulseAudio/PipeWire microphones on every desktop that has them.
//
// Usage:
//   node scripts/lib/gen-linux-dlopen-shim.mjs \
//     --pkg libva --soname libva.so.2 --out-dir <prefix> [--cc gcc]

import { execFileSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'

function parseArgs(argv) {
  const opts = { cc: process.env.CC || 'gcc' }
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i]
    if (flag === '--pkg' || flag === '--soname' || flag === '--out-dir' || flag === '--cc') {
      opts[flag.slice(2)] = argv[++i]
    } else {
      throw new Error(`Unknown flag: ${flag}`)
    }
  }
  if (!opts.pkg || !opts.soname || !opts['out-dir']) {
    throw new Error('Required: --pkg <name> --soname <lib.so.N> --out-dir <dir>')
  }
  return opts
}

function findSharedLibrary(soname, cc) {
  const candidates = [
    `/usr/lib/x86_64-linux-gnu/${soname}`,
    `/usr/lib64/${soname}`,
    `/usr/lib/${soname}`,
    `/lib/x86_64-linux-gnu/${soname}`,
    `/lib64/${soname}`,
    `/lib/${soname}`
  ]
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) return fs.realpathSync(candidate)
  }
  const printed = execFileSync(cc, [`-print-file-name=${soname}`], { encoding: 'utf8' }).trim()
  if (printed && printed !== soname && fs.existsSync(printed)) {
    return fs.realpathSync(printed)
  }
  const ldconfig = execFileSync('ldconfig', ['-p'], { encoding: 'utf8' })
  for (const line of ldconfig.split('\n')) {
    if (line.includes(soname) && line.includes('x86-64')) {
      const target = line.split('=>')[1]?.trim()
      if (target && fs.existsSync(target)) return fs.realpathSync(target)
    }
  }
  throw new Error(`Could not locate ${soname} on host`)
}

function exportedFunctions(soPath) {
  const out = execFileSync('nm', ['-D', '--defined-only', '-g', soPath], {
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024
  })
  const names = new Set()
  for (const line of out.split('\n')) {
    const parts = line.trim().split(/\s+/)
    if (parts.length < 3) continue
    const type = parts[1]
    if (type !== 'T' && type !== 'W') continue
    const raw = parts[2].split('@')[0]
    if (/^[A-Za-z_][A-Za-z0-9_]*$/.test(raw) && !raw.startsWith('_')) {
      names.add(raw)
    }
  }
  return [...names].sort()
}

function main() {
  const opts = parseArgs(process.argv.slice(2))
  const pkg = opts.pkg
  const soname = opts.soname
  const outDir = path.resolve(opts['out-dir'])
  const cc = opts.cc

  const soPath = findSharedLibrary(soname, cc)
  const syms = exportedFunctions(soPath)
  if (syms.length === 0) {
    throw new Error(`Found zero exported functions in ${soPath}`)
  }

  const libName = soname.replace(/\.so(?:\..*)?$/, '').replace(/^lib/, '')
  const prefix = `videorc_shim_${libName.replace(/[^a-zA-Z0-9_]/g, '_')}`
  const workDir = path.join(outDir, '_shim_work', libName)
  const libDir = path.join(outDir, 'lib')
  const pcDir = path.join(libDir, 'pkgconfig')
  fs.mkdirSync(workDir, { recursive: true })
  fs.mkdirSync(pcDir, { recursive: true })

  const cSource = [
    '#define _GNU_SOURCE',
    '#include <dlfcn.h>',
    '#include <pthread.h>',
    '#include <stdint.h>',
    '',
    `static intptr_t ${prefix}_missing(void) { return 0; }`,
    `void *${prefix}_ptrs[${syms.length}];`,
    `static const char *const ${prefix}_names[${syms.length}] = {`,
    ...syms.map((s) => `  "${s}",`),
    '};',
    `static pthread_once_t ${prefix}_once = PTHREAD_ONCE_INIT;`,
    '',
    `static void ${prefix}_load(void) {`,
    `  void *handle = dlopen("${soname}", RTLD_LAZY | RTLD_LOCAL);`,
    `  for (size_t i = 0; i < ${syms.length}; i++) {`,
    '    void *sym = handle ? dlsym(handle, ' + `${prefix}_names[i]) : (void *)0;`,
    `    ${prefix}_ptrs[i] = sym ? sym : (void *)${prefix}_missing;`,
    '  }',
    '}',
    '',
    `void ${prefix}_init(void) {`,
    `  pthread_once(&${prefix}_once, ${prefix}_load);`,
    '}',
    ''
  ].join('\n')

  const asmLines = [
    '.text',
    `.extern ${prefix}_init`,
    `.extern ${prefix}_ptrs`,
    ''
  ]
  for (let i = 0; i < syms.length; i += 1) {
    const sym = syms[i]
    const off = i * 8
    asmLines.push(
      `.section .text.${sym},"ax",@progbits`,
      `.globl ${sym}`,
      `.type ${sym},@function`,
      `${sym}:`,
      `  movq ${prefix}_ptrs+${off}(%rip), %rax`,
      '  testq %rax, %rax',
      `  jz .Linit_${i}`,
      '  jmp *%rax',
      `.Linit_${i}:`,
      '  pushq %rdi',
      '  pushq %rsi',
      '  pushq %rdx',
      '  pushq %rcx',
      '  pushq %r8',
      '  pushq %r9',
      '  pushq %rax',
      '  pushq %r10',
      '  pushq %r11',
      '  subq $128, %rsp',
      '  movdqu %xmm0, 0(%rsp)',
      '  movdqu %xmm1, 16(%rsp)',
      '  movdqu %xmm2, 32(%rsp)',
      '  movdqu %xmm3, 48(%rsp)',
      '  movdqu %xmm4, 64(%rsp)',
      '  movdqu %xmm5, 80(%rsp)',
      '  movdqu %xmm6, 96(%rsp)',
      '  movdqu %xmm7, 112(%rsp)',
      `  call ${prefix}_init@PLT`,
      '  movdqu 0(%rsp), %xmm0',
      '  movdqu 16(%rsp), %xmm1',
      '  movdqu 32(%rsp), %xmm2',
      '  movdqu 48(%rsp), %xmm3',
      '  movdqu 64(%rsp), %xmm4',
      '  movdqu 80(%rsp), %xmm5',
      '  movdqu 96(%rsp), %xmm6',
      '  movdqu 112(%rsp), %xmm7',
      '  addq $128, %rsp',
      '  popq %r11',
      '  popq %r10',
      '  popq %rax',
      '  popq %r9',
      '  popq %r8',
      '  popq %rcx',
      '  popq %rdx',
      '  popq %rsi',
      '  popq %rdi',
      `  jmp *${prefix}_ptrs+${off}(%rip)`,
      `.size ${sym}, .-${sym}`,
      ''
    )
  }
  asmLines.push('.section .note.GNU-stack,"",@progbits', '')

  const cFile = path.join(workDir, `${libName}.c`)
  const sFile = path.join(workDir, `${libName}.S`)
  const cObj = path.join(workDir, `${libName}_c.o`)
  const sObj = path.join(workDir, `${libName}_s.o`)
  const archive = path.join(libDir, `lib${libName}.a`)

  fs.writeFileSync(cFile, cSource)
  fs.writeFileSync(sFile, asmLines.join('\n'))
  execFileSync(cc, ['-O2', '-fPIC', '-c', cFile, '-o', cObj], { stdio: 'inherit' })
  execFileSync(cc, ['-fPIC', '-c', sFile, '-o', sObj], { stdio: 'inherit' })
  fs.rmSync(archive, { force: true })
  execFileSync('ar', ['rcs', archive, cObj, sObj], { stdio: 'inherit' })

  // Emit a pkg-config file that keeps the host headers' Cflags and Version
  // while linking ONLY our static dlopen shim + -ldl -lpthread.
  const hostVersion = execFileSync('pkg-config', ['--modversion', pkg], { encoding: 'utf8' }).trim()
  const hostCflags = execFileSync('pkg-config', ['--cflags', pkg], { encoding: 'utf8' }).trim()
  const pcContent = [
    `Name: ${pkg}`,
    `Description: Lazy dlopen shim for ${soname}`,
    `Version: ${hostVersion}`,
    `Libs: -L${libDir} -l${libName} -ldl -lpthread`,
    `Cflags: ${hostCflags}`,
    ''
  ].join('\n')
  fs.writeFileSync(path.join(pcDir, `${pkg}.pc`), pcContent)
  console.log(`[dlopen-shim] ${pkg} (${soname}): ${syms.length} symbols -> ${archive}`)
}

main()

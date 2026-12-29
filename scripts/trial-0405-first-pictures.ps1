# HOSTED WINDOWS ONLY. 10 rounds, old and new in changing order; every smoke is up to 5 takes. Counts, hides nothing.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'hosted machine only' }
$root = Join-Path $env:RUNNER_TEMP 'ab'; New-Item -ItemType Directory -Force $root | Out-Null
foreach ($b in 'old', 'new') { # the app's shader sources go where this build reads them (as in the parity job)
  node scripts/gpui-windows-debug-shaders.mjs restore --binary "D:\b\$b\target\debug\Videorc.exe" --from "D:\b\$b\target\debug\gpui-debug-shaders"
  if ($LASTEXITCODE) { throw "shaders $b" }
  Get-FileHash "D:\b\$b\target\debug\videorc-backend.exe" | ForEach-Object { "$b engine $($_.Hash)" }
}
New-Item -ItemType Directory -Force vendor\ffmpeg | Out-Null
Copy-Item 'D:\b\new\vendor\ffmpeg\windows-x64' 'vendor\ffmpeg\windows-x64' -Recurse -Force
$t0 = Get-Date
for ($i = 1; $i -le 10; $i++) {
  if (((Get-Date) - $t0).TotalMinutes -gt 38) { "stopped after round $($i-1)"; break }
  $order = if (($i + [int]$env:N) % 2) { 'old', 'new' } else { 'new', 'old' }
  foreach ($b in $order) {
    $o = "$root\$b-$i"; New-Item -ItemType Directory -Force $o | Out-Null
    $env:VIDEORC_GPUI_APP_BINARY = "D:\b\$b\target\debug\Videorc.exe"; $env:VIDEORC_SMOKE_OUTPUT_DIR = $o; $env:VIDEORC_SMOKE_STATE_DIR = "$env:RUNNER_TEMP\st\$b-$i"
    $env:VIDEORC_SMOKE_FFMPEG_PATH = "D:\b\$b\vendor\ffmpeg\windows-x64\bin\ffmpeg.exe"; $env:VIDEORC_SMOKE_FFPROBE_PATH = "D:\b\$b\vendor\ffmpeg\windows-x64\bin\ffprobe.exe"
    $s = Get-Date; node scripts/smoke-record-latency-app.mjs *> "$o\log.txt"; $rc = $LASTEXITCODE
    $runs = @(Get-ChildItem $o -Recurse -Filter '*.startup.json' | Sort-Object Name | ForEach-Object { [regex]::Match((Get-Content $_ -Raw), '"maxRepeatedFrameRun": (\d+)').Groups[1].Value })
    "ROUND $i $b rc=$rc takes=$($runs.Count) runs=$($runs -join ',') $([int]((Get-Date)-$s).TotalSeconds)s" | Tee-Object -Append "$root\summary.txt"
    if ($rc) { Select-String -Path "$o\log.txt" -Pattern 'outcome: FAIL' | Select-Object -First 1 | ForEach-Object { "   $($_.Line.Substring(0, [math]::Min(230, $_.Line.Length)))" } }
  }
}
exit 0

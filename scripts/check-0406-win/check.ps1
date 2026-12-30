# HOSTED WINDOWS ONLY. The signed Windows files: signatures, install by hand over the old version, start on the kept and on a fresh
# profile, a recording through the package's own engine, and the update from the old version through the updater itself.
# No camera, microphone or screen is opened. No step hides a failure.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'hosted machine only' }
$here = $PSScriptRoot; $c = @{}; Get-Content "$here/env" | ForEach-Object { $k, $v = $_ -split '=', 2; $c[$k] = $v }
$w = Join-Path $env:RUNNER_TEMP 'win'; $rec = Join-Path $env:RUNNER_TEMP 'records'; New-Item -ItemType Directory -Force $w, "$w/old", "$w/new", $rec | Out-Null
$dir = Join-Path $env:LOCALAPPDATA 'Programs\Videorc'; $script:bad = @()
function Say($m) { "[$((Get-Date).ToUniversalTime().ToString('HH:mm:ss'))] $m" | Tee-Object -Append "$rec/check.log" | Out-Host }
function Need($ok, $m) { if ($ok) { Say "OK    $m" } else { Say "FAIL  $m"; $script:bad += $m } }
function Version { (Get-Content "$dir\resources\version.txt" -Raw).Trim() }
function Shot($n) {
  try {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing; $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $m = New-Object System.Drawing.Bitmap $b.Width, $b.Height; $g = [System.Drawing.Graphics]::FromImage($m); $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $m.Save("$rec/$n.png", [System.Drawing.Imaging.ImageFormat]::Png); $g.Dispose(); $m.Dispose()
  } catch { Say "no screenshot $n : $($_.Exception.Message)" }
}
function Left { @(Get-Process Videorc, videorc-backend -ErrorAction SilentlyContinue).Count }
function Install($exe, $v) {
  $p = Start-Process $exe -ArgumentList '/S' -Wait -PassThru; Need ($p.ExitCode -eq 0) "installer $v ends with 0 (got $($p.ExitCode))"
  Need ((Version) -eq $v) "installed version is $v (got $(Version))"
}
function Start-App($prof, $n, $feed) {
  $env:VIDEORC_USER_DATA_DIR = $prof; if ($feed) { $env:VIDEORC_UPDATE_FEED_URL = $feed } else { Remove-Item Env:VIDEORC_UPDATE_FEED_URL -ErrorAction SilentlyContinue }
  if ($feed -or $script:live) { Remove-Item Env:VIDEORC_DISABLE_AUTO_UPDATE -ErrorAction SilentlyContinue } else { $env:VIDEORC_DISABLE_AUTO_UPDATE = '1' }
  $p = Start-Process "$dir\Videorc.exe" -PassThru -RedirectStandardOutput "$rec/$n.out.log" -RedirectStandardError "$rec/$n.err.log"; $t = Get-Date; $s = $null
  while (((Get-Date) - $t).TotalSeconds -lt 120 -and -not $p.HasExited) {
    if (Get-CimInstance Win32_Process -Filter "ParentProcessId = $($p.Id)" | Where-Object { $_.ExecutablePath -ieq "$dir\videorc-backend.exe" }) { $s = [math]::Round(((Get-Date) - $t).TotalSeconds, 1); break }
    Start-Sleep -Milliseconds 500
  }
  Need ($null -ne $s) "$n : the engine starts (after $s s)"; Start-Sleep 30; $p.Refresh(); Need (-not $p.HasExited) "$n : the app is still running after 30 s (window '$($p.MainWindowTitle)')"; Shot $n; $p
}
function Quit($p, $n) {
  $p.Refresh(); if (-not $p.HasExited) { $null = $p.CloseMainWindow() }
  for ($i = 0; $i -lt 180 -and (Left); $i++) { Start-Sleep -Milliseconds 500 }; Need ((Left) -eq 0) "$n : nothing is left running after the window is closed ($([math]::Round($i/2)) s)"
}
function Logs($prof, $n) { if (Test-Path "$prof\logs") { Copy-Item "$prof\logs" "$rec/$n-logs" -Recurse -Force } }

$oldExe = "$w/old/Videorc-$($c.OLD)-win-x64.exe"; $newExe = "$w/new/Videorc-$($c.NEW)-win-x64.exe"
gh release download "v$($c.OLD)" -R TheOrcDev/videorc -p "Videorc-$($c.OLD)-win-x64.exe" -D "$w/old"; if ($LASTEXITCODE) { throw 'old installer' }
if ($c.OLD_SHA) { Need ((Get-FileHash $oldExe).Hash.ToLower() -eq $c.OLD_SHA) 'old installer is the published one' }
if ($c.MODE -eq 'candidate') { gh run download $c.SIGN_RUN -R TheOrcDev/videorc -n "gpui-windows-signed-$($c.SIGN_RUN)-1" -D "$w/new" } elseif ($c.MODE -eq 'live') { curl.exe -sSfL -o $newExe "https://www.videorc.com/api/updates/gpui/Videorc-$($c.NEW)-win-x64.exe" } else { gh release download "v$($c.NEW)" -R TheOrcDev/videorc -p "Videorc-$($c.NEW)-win-x64.exe" -D "$w/new" }
if ($LASTEXITCODE) { throw 'new installer' }
Need ((Get-FileHash $newExe).Hash.ToLower() -eq $c.NEW_SHA) "installer $($c.NEW) has the expected SHA-256"

if ($c.MODE -ne 'live') { # checked before publishing; live only answers what could not be asked then
Say '--- signatures and install by hand over the old version'
$prof = "$w/profile"; python "$here/seed.py" $prof $c.NEW; if ($LASTEXITCODE) { throw 'seed' }
Install $oldExe $c.OLD; $p = Start-App $prof 'old'; Quit $p 'old'; python "$here/kept.py" $prof; Need ($LASTEXITCODE -eq 0) 'old version keeps the profile'
Install $newExe $c.NEW
foreach ($f in @($newExe, "$dir\Videorc.exe", "$dir\videorc-backend.exe", "$dir\videorc-mcp.exe", "$dir\Uninstall Videorc.exe")) { $s = Get-AuthenticodeSignature $f; Need ($s.Status -eq 'Valid' -and $s.SignerCertificate.Subject -match 'CN=Uros Miric' -and $s.TimeStamperCertificate) "signature $(Split-Path -Leaf $f): $($s.Status), $($s.SignerCertificate.Subject.Split(',')[0]), timestamp $([bool]$s.TimeStamperCertificate)" }
foreach ($f in @('ffmpeg.exe', 'ffprobe.exe', 'ffmpeg-capture.exe')) { Need (Test-Path "$dir\resources\ffmpeg\bin\$f") "$f is there" }
$k = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\dc132180-0846-56c7-9bcd-5739e177950a'; Need ($k.DisplayVersion -eq $c.NEW) "Windows lists version $($k.DisplayVersion)"
$p = Start-App $prof 'new-kept'; Quit $p 'new-kept'; Logs $prof 'new-kept'; python "$here/kept.py" $prof; Need ($LASTEXITCODE -eq 0) 'settings are kept after the update by hand'

Say '--- first start on a fresh profile'
$p = Start-App "$w/fresh" 'fresh'; Quit $p 'fresh'; Logs "$w/fresh" 'fresh'

Say '--- a recording through the package engine and its own FFmpeg (test picture)'
Remove-Item Env:VIDEORC_USER_DATA_DIR; node "$here/pkg-record.mjs" (Resolve-Path "$here/../..").Path "$dir\videorc-backend.exe" "$dir\resources\ffmpeg\bin\ffmpeg.exe" "$rec/pkg" 2>&1 | Tee-Object "$rec/pkg-record.log" | Select-Object -Last 14 | Out-Host
Need ([bool](Select-String -Quiet 'PKG RECORD OK' "$rec/pkg-record.log")) 'the package records a test picture'

$u = Start-Process "$dir\Uninstall Videorc.exe" -ArgumentList '/S' -Wait -PassThru; for ($i = 0; $i -lt 60 -and (Test-Path "$dir\Videorc.exe"); $i++) { Start-Sleep 1 }; Need (-not (Test-Path "$dir\Videorc.exe")) 'uninstall removes the app'
}
if ($c.MODE -eq 'candidate') { if ($script:bad.Count) { Say "NOT OK: $($script:bad -join ' | ')"; exit 1 }; Say 'ALL OK candidate (signed builds read only the public feed, so the updater is checked after publishing)'; exit 0 }
Say '--- update through the updater'
Install $oldExe $c.OLD; $prof2 = "$w/profile2"; python "$here/seed.py" $prof2 $c.NEW; $feed = $null; $script:live = $c.MODE -eq 'live'
if (-not $script:live) {
  $sha = [Convert]::ToBase64String([Security.Cryptography.SHA512]::HashData([IO.File]::ReadAllBytes($newExe))); $n = Split-Path -Leaf $newExe; $z = (Get-Item $newExe).Length
  if (-not (Test-Path "$w/new/latest.yml")) { "version: $($c.NEW)`nfiles:`n  - url: $n`n    sha512: $sha`n    size: $z`npath: $n`nsha512: $sha`nreleaseDate: '2026-12-28T00:00:00.000Z'`n" | Set-Content -NoNewline "$w/new/latest.yml" }
  $srv = Start-Process python -ArgumentList '-m', 'http.server', '8931', '--bind', '127.0.0.1', '--directory', "$w/new" -PassThru -RedirectStandardError "$rec/feed-server.log" -RedirectStandardOutput "$rec/feed-server.out"; $feed = 'http://127.0.0.1:8931/'
  for ($i = 0; $i -lt 60; $i++) { try { $a = Invoke-WebRequest "${feed}latest.yml"; break } catch { Start-Sleep 1 } }; Need ($null -ne $a) 'the local feed answers'
}
$p = Start-App $prof2 'updater' $feed; $t = Get-Date; $ready = $false
while (((Get-Date) - $t).TotalSeconds -lt 420 -and -not $ready) { $ready = [bool](Select-String -Quiet -Path "$rec/updater.*.log", "$prof2\logs\*.log" -Pattern '\[updater\].*(ready|downloaded|verified|will install|installs)' -ErrorAction SilentlyContinue); Start-Sleep 3 }
Select-String -Path "$rec/updater.*.log", "$prof2\logs\*.log" -Pattern '\[updater\]' -ErrorAction SilentlyContinue | Select-Object -Last 20 | ForEach-Object { $_.Line } | Out-Host
Need $ready "the updater has $($c.NEW) ready after $([math]::Round(((Get-Date) - $t).TotalSeconds)) s"; Shot 'updater-ready'; Quit $p 'updater'
for ($i = 0; $i -lt 180 -and ((-not (Test-Path "$dir\resources\version.txt")) -or (Version) -ne $c.NEW); $i++) { Start-Sleep 1 }; Need ((Version) -eq $c.NEW) "the update installed $(Version) after the quit ($i s)"
Start-Sleep 5; Get-Process Videorc, videorc-backend -ErrorAction SilentlyContinue | ForEach-Object { Say "running after the update: $($_.Name) $($_.Id)"; $_.CloseMainWindow() | Out-Null }; for ($i = 0; $i -lt 120 -and (Left); $i++) { Start-Sleep -Milliseconds 500 }
$script:live = $false; $p = Start-App $prof2 'after-update'; Quit $p 'after-update'; Logs $prof2 'after-update'; python "$here/kept.py" $prof2; Need ($LASTEXITCODE -eq 0) 'settings are kept after the update'
if ($srv) { Stop-Process -Id $srv.Id -ErrorAction SilentlyContinue }
if ($script:bad.Count) { Say "NOT OK: $($script:bad -join ' | ')"; exit 1 }; Say "ALL OK $($c.MODE) $($c.OLD) -> $($c.NEW)"

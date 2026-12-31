# Installs a Herzbar setup over the running copy: quits Herzbar by PID (graceful taskkill, never by name, never forced),
# runs the setup silently until the installed version matches the setup's, then starts Herzbar through explorer.exe
# (so it is not a child of the caller, e.g. Claude's MSIX sandbox).
# The first Herzbar install replaces Lucent (the former name): a running Lucent is quit the same way, the setup removes
# its install, and Herzbar's first start copies %APPDATA%\lucent to %APPDATA%\herzbar (the old folder stays).
#   .\herzbar-install.ps1 -Setup <path to Herzbar_<version>_<arch>-setup.exe>
param([Parameter(Mandatory = $true)][string]$Setup)
$exe = [IO.Path]::GetFullPath("$env:LOCALAPPDATA\Herzbar\herzbar.exe")
$old = [IO.Path]::GetFullPath("$env:LOCALAPPDATA\Lucent\lucent.exe")
function Running { @(Get-Process herzbar, lucent -ErrorAction SilentlyContinue | Where-Object { $_.Path -and (([IO.Path]::GetFullPath($_.Path) -ieq $exe) -or ([IO.Path]::GetFullPath($_.Path) -ieq $old)) }) }
$p = Running
"found $($p.Count)"
# Build 160 and later quit on their own link, which does not depend on a window message arriving (157 twice ignored
# taskkill's close). Older builds ignore the link and are closed by taskkill as before.
$t = 0
if ($p.Count) {
  try { Start-Process "herzbar://app/quit" -ErrorAction Stop } catch { "quit link not available: $($_.Exception.Message)" }
  while (($p | Where-Object { -not $_.HasExited }) -and $t -lt 10) { Start-Sleep 1; $t++; $p | ForEach-Object { $_.Refresh() } }
}
$alive = @($p | Where-Object { -not $_.HasExited })
if ($alive.Count) {
  "quit link left $($alive.Count) running: taskkill"
  foreach ($x in $alive) { "taskkill $($x.Id): " + ((taskkill /PID $x.Id 2>&1 | Out-String).Trim()) }
  $w = 0; while (($p | Where-Object { -not $_.HasExited }) -and $w -lt 25) { Start-Sleep 1; $w++; $t++; $p | ForEach-Object { $_.Refresh() } }
}
if ($p | Where-Object { -not $_.HasExited }) {
  "STILL RUNNING - not forcing"
  $log = "$env:APPDATA\herzbar\exit.log"
  if (Test-Path $log) { "exit.log, last 20 lines:"; Get-Content $log -Tail 20 }
  exit 2
}
"quit after ${t}s"
$want = [regex]::Match([IO.Path]::GetFileName($Setup), '_([0-9][^_]*)_(x64|arm64)').Groups[1].Value
Start-Sleep 2
for ($try = 1; $try -le 3; $try++) {
  $sp = Start-Process $Setup -ArgumentList '/S' -Wait -PassThru
  $got = if (Test-Path $exe) { (Get-Item $exe).VersionInfo.ProductVersion } else { '' }
  "setup try $try exit=$($sp.ExitCode) got=$got want=$want"
  if ($got -eq $want) { break }
  Start-Sleep 3
}
if (-not (Test-Path $exe)) { "NOT INSTALLED: $exe is missing"; exit 3 }
"version=" + (Get-Item $exe).VersionInfo.ProductVersion
"old install present=" + (Test-Path $old)
Start-Sleep 3
# The setup may have started Herzbar itself, as a child of this script: quit that copy and start it detached instead.
$r = Running
foreach ($x in $r) { taskkill /PID $x.Id 2>&1 | Out-Null }
$t = 0; while ($t -lt 25 -and (Running).Count) { Start-Sleep 1; $t++ }
& "$env:WINDIR\explorer.exe" $exe; Start-Sleep 6
$r = @(Get-Process herzbar -ErrorAction SilentlyContinue | Where-Object { $_.Path -and [IO.Path]::GetFullPath($_.Path) -ieq $exe })
"running=" + $r.Count
"data folder present=" + (Test-Path "$env:APPDATA\herzbar\herzbar.db")

# Installs a Lucent setup over the running copy: quits Lucent by PID (graceful taskkill, never by name, never forced),
# runs the setup silently until the installed version matches the setup's, then starts Lucent through explorer.exe
# (so it is not a child of the caller, e.g. Claude's MSIX sandbox).
#   .\lucent-install.ps1 -Setup <path to Lucent_<version>_<arch>-setup.exe>
param([Parameter(Mandatory = $true)][string]$Setup)
$exe = [IO.Path]::GetFullPath("$env:LOCALAPPDATA\Lucent\lucent.exe")
$p = @(Get-Process lucent -ErrorAction SilentlyContinue | Where-Object { $_.Path -and [IO.Path]::GetFullPath($_.Path) -ieq $exe })
"found $($p.Count)"
foreach ($x in $p) { taskkill /PID $x.Id 2>&1 | Out-Null }
$t = 0; while (($p | Where-Object { -not $_.HasExited }) -and $t -lt 25) { Start-Sleep 1; $t++; $p | ForEach-Object { $_.Refresh() } }
if ($p | Where-Object { -not $_.HasExited }) { "STILL RUNNING - not forcing"; exit 2 }
"quit after ${t}s"
$want = [regex]::Match([IO.Path]::GetFileName($Setup), '_([0-9][^_]*)_(x64|arm64)').Groups[1].Value
Start-Sleep 2
for ($try = 1; $try -le 3; $try++) {
  $sp = Start-Process $Setup -ArgumentList '/S' -Wait -PassThru
  $got = (Get-Item $exe).VersionInfo.ProductVersion
  "setup try $try exit=$($sp.ExitCode) got=$got want=$want"
  if ($got -eq $want) { break }
  Start-Sleep 3
}
"version=" + (Get-Item $exe).VersionInfo.ProductVersion
Start-Sleep 3
# The setup may have started Lucent itself, as a child of this script: quit that copy and start it detached instead.
$r = @(Get-Process lucent -ErrorAction SilentlyContinue | Where-Object { $_.Path -and [IO.Path]::GetFullPath($_.Path) -ieq $exe })
foreach ($x in $r) { taskkill /PID $x.Id 2>&1 | Out-Null }
$t = 0; while ($t -lt 25 -and @(Get-Process lucent -ErrorAction SilentlyContinue | Where-Object { $_.Path -and [IO.Path]::GetFullPath($_.Path) -ieq $exe }).Count) { Start-Sleep 1; $t++ }
$r = $null
if (-not $r) { & "$env:WINDIR\explorer.exe" $exe; Start-Sleep 6; $r = @(Get-Process lucent | Where-Object { $_.Path -and [IO.Path]::GetFullPath($_.Path) -ieq $exe }) }
"running=" + $r.Count

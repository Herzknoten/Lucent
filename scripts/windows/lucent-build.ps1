# Builds Lucent from the fork on Richard's Windows laptop: fast-forwards stack-widgets, runs the Rust unit tests,
# then the NSIS installer. Prints the setup this run produced (pass it to lucent-install.ps1).
# Fails closed: any failed step (fetch, fast-forward, npm ci, tests, tauri build) exits nonzero, and a setup
# older than this run is never printed. Explicit $LASTEXITCODE checks are used instead of
# $ErrorActionPreference = 'Stop', which in Windows PowerShell 5.1 turns git's ordinary stderr into a terminating error.
#   .\lucent-build.ps1 [-Repo <fork checkout>] [-BuildCache C:\BuildCache\lucent] [-Arch x64|arm64]
param(
  [string]$Repo = "$env:USERPROFILE\src\lucent-fork",
  [string]$BuildCache = 'C:\BuildCache\lucent',
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64'
)
$started = Get-Date
function Fail([string]$what, [int]$code) { "$what FAILED (exit $code)"; exit $(if ($code) { $code } else { 1 }) }
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('Path', 'User')
$env:CARGO_TARGET_DIR = $BuildCache
Set-Location $Repo
git fetch origin stack-widgets 2>&1 | ForEach-Object { "$_" }
if ($LASTEXITCODE -ne 0) { Fail 'git fetch' $LASTEXITCODE }
git merge --ff-only FETCH_HEAD 2>&1 | ForEach-Object { "$_" }
if ($LASTEXITCODE -ne 0) { Fail 'git merge --ff-only' $LASTEXITCODE }
git log -1 --oneline
$npm = npm ci 2>&1 | ForEach-Object { "$_" }
$code = $LASTEXITCODE
$npm | Select-Object -Last 2
if ($code -ne 0) { Fail 'npm ci' $code }
Set-Location src-tauri
# Capture first, then filter, so the pipe cannot swallow cargo's exit code.
$tests = cargo test --lib 2>&1 | ForEach-Object { "$_" }
$code = $LASTEXITCODE
$tests | Select-String 'test result|FAILED|panicked'
if ($code -ne 0) { 'TESTS_FAILED'; exit $code }
Set-Location ..
# The build log sits next to the checkout (not inside it).
$log = Join-Path (Split-Path $Repo -Parent) 'lucent-fork-tauribuild.log'
if ($Arch -eq 'arm64') {
  npm run tauri build -- --target aarch64-pc-windows-msvc *> $log
  $bundle = Join-Path $BuildCache 'aarch64-pc-windows-msvc\release\bundle\nsis'
} else {
  npm run tauri build *> $log
  $bundle = Join-Path $BuildCache 'release\bundle\nsis'
}
$code = $LASTEXITCODE
"TAURI_EXIT=$code"
if ($code -ne 0) { "Log: $log"; exit $code }
$setup = Get-ChildItem (Join-Path $bundle "*_$Arch-setup.exe") -ErrorAction SilentlyContinue |
  Where-Object { $_.LastWriteTime -gt $started } | Sort-Object LastWriteTime | Select-Object -Last 1
if (-not $setup) { 'NO_FRESH_SETUP'; "Log: $log"; exit 1 }
$setup | Select-Object FullName, LastWriteTime

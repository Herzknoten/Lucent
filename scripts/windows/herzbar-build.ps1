# Builds Herzbar (the former Lucent fork) from the fork on Richard's Windows laptop: fast-forwards stack-widgets, runs the Rust unit tests,
# then the NSIS installer. Prints the setup this run produced (pass it to herzbar-install.ps1).
# Fails closed: any failed step (fetch, fast-forward, npm ci, tests, tauri build) exits nonzero, and a setup
# older than this run is never printed. Explicit $LASTEXITCODE checks are used instead of
# $ErrorActionPreference = 'Stop', which in Windows PowerShell 5.1 turns git's ordinary stderr into a terminating error.
# -BuildProfile `local` (default, build 98): release code built in parallel and incrementally (Cargo.toml [profile.local]);
# `release` is the slow, smallest build. Tests run when this pull changed src-tauri (or always with -AlwaysTest).
# The last line `SETUP=<path>` is what Herzbar's quiet updater reads.
#   .\herzbar-build.ps1 [-Repo <fork checkout>] [-BuildCache C:\BuildCache\lucent] [-Arch x64|arm64] [-BuildProfile local|release] [-AlwaysTest]
param(
  [string]$Repo = "$env:USERPROFILE\src\lucent-fork",
  [string]$BuildCache = 'C:\BuildCache\lucent',
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64',
  [ValidateSet('local', 'release')][string]$BuildProfile = 'local',
  [switch]$AlwaysTest
)
$started = Get-Date
function Fail([string]$what, [int]$code) { "$what FAILED (exit $code)"; exit $(if ($code) { $code } else { 1 }) }
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('Path', 'User')
$env:CARGO_TARGET_DIR = $BuildCache
Set-Location $Repo
$before = git rev-parse HEAD
git fetch origin stack-widgets 2>&1 | ForEach-Object { "$_" }
if ($LASTEXITCODE -ne 0) { Fail 'git fetch' $LASTEXITCODE }
git merge --ff-only FETCH_HEAD 2>&1 | ForEach-Object { "$_" }
if ($LASTEXITCODE -ne 0) { Fail 'git merge --ff-only' $LASTEXITCODE }
git log -1 --oneline
$npm = npm ci 2>&1 | ForEach-Object { "$_" }
$code = $LASTEXITCODE
$npm | Select-Object -Last 2
if ($code -ne 0) { Fail 'npm ci' $code }
$rust = @(git diff --name-only $before HEAD -- src-tauri)
if ($AlwaysTest -or $rust.Count -gt 0 -or $before -eq (git rev-parse HEAD)) {
  Set-Location src-tauri
  # Capture first, then filter, so the pipe cannot swallow cargo's exit code.
  $tests = cargo test --lib 2>&1 | ForEach-Object { "$_" }
  $code = $LASTEXITCODE
  $tests | Select-String 'test result|FAILED|panicked'
  if ($code -ne 0) { 'TESTS_FAILED'; exit $code }
  Set-Location ..
} else {
  'TESTS_SKIPPED (no change under src-tauri)'
}
# The build log sits next to the checkout (not inside it).
$log = Join-Path (Split-Path $Repo -Parent) 'lucent-fork-tauribuild.log'
if ($Arch -eq 'arm64') {
  npm run tauri build -- --bundles nsis --target aarch64-pc-windows-msvc -- --profile $BuildProfile *> $log
  $bundle = Join-Path $BuildCache "aarch64-pc-windows-msvc\$BuildProfile\bundle\nsis"
} else {
  npm run tauri build -- --bundles nsis -- --profile $BuildProfile *> $log
  $bundle = Join-Path $BuildCache "$BuildProfile\bundle\nsis"
}
$code = $LASTEXITCODE
"TAURI_EXIT=$code"
if ($code -ne 0) { "Log: $log"; exit $code }
$setup = Get-ChildItem (Join-Path $bundle "*_$Arch-setup.exe") -ErrorAction SilentlyContinue |
  Where-Object { $_.LastWriteTime -gt $started } | Sort-Object LastWriteTime | Select-Object -Last 1
if (-not $setup) { 'NO_FRESH_SETUP'; "Log: $log"; exit 1 }
$setup | Select-Object FullName, LastWriteTime
"SETUP=$($setup.FullName)"

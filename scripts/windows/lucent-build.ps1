# Builds Lucent from the fork on Richard's Windows laptop: fast-forwards stack-widgets, runs the Rust unit tests,
# then the NSIS installer. Prints the newest setup it produced (pass it to lucent-install.ps1).
#   .\lucent-build.ps1 [-Repo <fork checkout>] [-BuildCache C:\BuildCache\lucent] [-Arch x64|arm64]
param(
  [string]$Repo = "$env:USERPROFILE\src\lucent-fork",
  [string]$BuildCache = 'C:\BuildCache\lucent',
  [ValidateSet('x64', 'arm64')][string]$Arch = 'x64'
)
$env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('Path', 'User')
$env:CARGO_TARGET_DIR = $BuildCache
Set-Location $Repo
git fetch origin stack-widgets 2>&1
git merge --ff-only FETCH_HEAD 2>&1
git log -1 --oneline
npm ci 2>&1 | Select-Object -Last 2
Set-Location src-tauri
cargo test --lib 2>&1 | Select-String 'test result|FAILED|panicked'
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
"TAURI_EXIT=$LASTEXITCODE"
Get-ChildItem (Join-Path $bundle "*_$Arch-setup.exe") | Sort-Object LastWriteTime | Select-Object -Last 1 FullName, LastWriteTime

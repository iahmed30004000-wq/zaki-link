# Publish the already-built, signed installer to the relay's update feed.
#   1) cd desklink\app; $env:CARGO_TARGET_DIR='C:/Users/LOQ/dlt'; $env:TAURI_SIGNING_PRIVATE_KEY='E:/zaki-link/.keys/zakilink-updater.key'
#      npm run build            # = node scripts/build-helper.mjs (builds + stages the helper, fails if missing)
#                               #   then tauri build --config src-tauri/tauri.helper.conf.json -- -j 2 (ships it + the uninstall hook)
#   2) powershell -File release.ps1 -Notes "what changed"
#      (or: release.ps1 -Build -Notes "..."  does step 1 first, then publishes)
# Without -Build this script only VERIFIES that the installer was built with a fresh helper; it never builds
# it silently after the fact (that would make the installer older than the helper it claims to contain).
# Installed apps pick it up within 6 hours (or 15 s after they start) and show an "update now" banner.
param(
  [switch]$Build,
  [string]$Notes = '',
  [string]$Server = 'https://link.zakiai.io',
  [string]$Bundle = 'C:\Users\LOQ\dlt\release\bundle\nsis'
)
$ErrorActionPreference = 'Stop'
if ($Build) {
  Push-Location "$PSScriptRoot\desklink\app"
  try {
    & npm run build
    if ($LASTEXITCODE -ne 0) { throw "npm run build failed ($LASTEXITCODE)" }
  } finally { Pop-Location }
}
$conf = Get-Content "$PSScriptRoot\desklink\app\src-tauri\tauri.conf.json" -Raw | ConvertFrom-Json
$ver = $conf.version
$token = (Get-Content "$PSScriptRoot\.keys\update-token.txt" -Raw).Trim()
$src = Join-Path $Bundle "Zaki Link_${ver}_x64-setup.exe"
if (-not (Test-Path $src)) { throw "missing $src - build first" }
# the installer must ship the secure-desktop helper: it has to exist, look like a real exe, and the
# installer must have been built AFTER it was staged (otherwise it was built without the resource)
$helper = "$PSScriptRoot\desklink\app\src-tauri\resources\zakilink-helper.exe"
if (-not (Test-Path $helper)) { throw "missing $helper - run 'npm run build:helper' in desklink\app, then rebuild the installer with --config src-tauri/tauri.helper.conf.json" }
if ((Get-Item $helper).Length -lt 200KB) { throw "$helper is too small to be the helper - rebuild it" }
# the staged helper must be newer than every helper source file (otherwise it is a stale build)
$srcDir = "$PSScriptRoot\desklink\app\helper"
$newest = Get-ChildItem -Path "$srcDir\src", "$srcDir\Cargo.toml" -Recurse -File | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if ($newest.LastWriteTime -gt (Get-Item $helper).LastWriteTime) { throw "the staged helper is older than $($newest.FullName): run 'npm run build:helper' (or release.ps1 -Build)" }
if ((Get-Item $src).LastWriteTime -lt (Get-Item $helper).LastWriteTime) { throw "the installer is older than ${helper}: it was built without (or with an older) helper - rebuild with --config src-tauri/tauri.helper.conf.json" }
if (-not (Test-Path "$src.sig")) { throw "missing signature $src.sig - build with TAURI_SIGNING_PRIVATE_KEY set" }
$name = "ZakiLink_${ver}_x64-setup.exe"
$sig = (Get-Content "$src.sig" -Raw).Trim()
$feed = [ordered]@{
  version = $ver; notes = $Notes; pub_date = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
  platforms = @{ 'windows-x86_64' = [ordered]@{ signature = $sig; url = "$Server/update/files/$name" } }
}
$tmp = Join-Path $env:TEMP 'zl-latest.json'
[IO.File]::WriteAllText($tmp, ($feed | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding $false))
function Push($file, $remote) {
  $code = curl.exe -s -o NUL -w '%{http_code}' -X PUT -H "Authorization: Bearer $token" --data-binary "@$file" "$Server/update/files/$remote"
  if ($code -ne '200') { throw "upload of $remote failed: HTTP $code" }
  "uploaded $remote"
}
Push $src $name          # installer first, feed last: clients never see a feed that points to a missing file
Push $tmp 'latest.json'
Remove-Item $tmp -Force
"released v$ver"

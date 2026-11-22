# Publish the already-built, signed installer to the relay's update feed.
#   1) cd desklink\app; $env:CARGO_TARGET_DIR='C:/Users/LOQ/dlt'; $env:TAURI_SIGNING_PRIVATE_KEY='E:/zaki-link/.keys/zakilink-updater.key'
#      npm run build:helper     # builds helper\ (release) and stages src-tauri\resources\zakilink-helper.exe (fails if missing)
#      npx tauri build --config src-tauri/tauri.helper.conf.json -- -j 2     # ships it in the installer (npm run build does both)
#   2) powershell -File release.ps1 -Notes "what changed"
# Installed apps pick it up within 6 hours (or 15 s after they start) and show an "update now" banner.
param(
  [string]$Notes = '',
  [string]$Server = 'https://link.zakiai.io',
  [string]$Bundle = 'C:\Users\LOQ\dlt\release\bundle\nsis'
)
$ErrorActionPreference = 'Stop'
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
if ((Get-Item $src).LastWriteTime -lt (Get-Item $helper).LastWriteTime) { throw "the installer is older than $helper: it was built without (or with an older) helper - rebuild with --config src-tauri/tauri.helper.conf.json" }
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

# Makes the ONE Android release key and walks you through putting it into GitHub as secrets. Run it ONCE, on your own PC:
#     powershell -ExecutionPolicy Bypass -File desklink\mobile\tools\make-release-key.ps1
# - The key file and its passwords stay in the `.keys` folder (ignored by Git, never uploaded). BACK THAT FOLDER UP: GitHub never
#   shows a secret again, and if the key is lost every phone has to uninstall the app once more before it can update.
# - It will not overwrite an existing key.
# - For each secret it puts the value on the clipboard and waits: you paste it in the GitHub page, then press Enter here.
$ErrorActionPreference = 'Stop'

function Find-Keytool {
  $c = Get-Command keytool -ErrorAction SilentlyContinue
  if ($c) { return $c.Source }
  $cands = @()
  if ($env:JAVA_HOME) { $cands += (Join-Path $env:JAVA_HOME 'bin\keytool.exe') }
  $cands += "$env:ProgramFiles\Android\Android Studio\jbr\bin\keytool.exe"
  $cands += "$env:ProgramFiles\Android\Android Studio1\jbr\bin\keytool.exe"
  foreach ($root in @("$env:ProgramFiles\Java", "$env:ProgramFiles\Eclipse Adoptium", "$env:ProgramFiles\Microsoft")) {
    if (Test-Path $root) { $cands += (Get-ChildItem $root -Recurse -Filter keytool.exe -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName }) }
  }
  foreach ($p in $cands) { if ($p -and (Test-Path $p)) { return $p } }
  throw 'keytool not found. Install Java once:  winget install EclipseAdoptium.Temurin.17.JDK   then open a NEW PowerShell window and run this again.'
}

function New-Secret([int]$n) {
  $chars = (48..57) + (65..90) + (97..122)
  -join (1..$n | ForEach-Object { [char]($chars | Get-Random) })
}

$repo = Resolve-Path (Join-Path $PSScriptRoot '..\..\..')
$keys = Join-Path $repo '.keys'
New-Item -ItemType Directory -Force -Path $keys | Out-Null
$jks = Join-Path $keys 'zakilink-android-release.jks'
$info = Join-Path $keys 'zakilink-android-release.txt'
if (Test-Path $jks) { throw "A key already exists: $jks. Not touching it." }

$keytool = Find-Keytool
$alias = 'zakilink'
$pw = New-Secret 28
& $keytool -genkeypair -keystore $jks -storetype PKCS12 -alias $alias -keyalg RSA -keysize 2048 -validity 10000 `
  -storepass $pw -keypass $pw -dname 'CN=Zaki Link, O=Zaki Link'
if ($LASTEXITCODE -ne 0 -or -not (Test-Path $jks)) { throw 'keytool failed' }
@("alias: $alias", "password: $pw", "file: $jks") | Set-Content -Encoding ASCII $info
Write-Host "`nKey made: $jks"
Write-Host "Passwords: $info   <- back up the whole .keys folder somewhere safe (not in Git)`n" -ForegroundColor Yellow

$b64 = [Convert]::ToBase64String([IO.File]::ReadAllBytes($jks))
$tokenFile = Join-Path $keys 'update-token.txt'
$token = if (Test-Path $tokenFile) { (Get-Content $tokenFile -Raw).Trim() } else { '' }
$tauriFile = Join-Path $keys 'zakilink-updater.key'
$tauri = if (Test-Path $tauriFile) { (Get-Content $tauriFile -Raw).Trim() } else { '' }
$steps = @(
  @('ANDROID_KEYSTORE_BASE64', $b64),
  @('ANDROID_KEYSTORE_PASSWORD', $pw),
  @('ANDROID_KEY_ALIAS', $alias),
  @('ANDROID_KEY_PASSWORD', $pw)
)
if ($token) { $steps += ,@('UPDATE_TOKEN', $token) }
if ($tauri) { $steps += ,@('TAURI_SIGNING_PRIVATE_KEY', $tauri) }
Write-Host 'GitHub page: the repository > Settings > Secrets and variables > Actions > New repository secret'
foreach ($s in $steps) {
  Set-Clipboard -Value $s[1]
  Read-Host ("Name: {0}   (the value is on the clipboard: paste it in 'Secret', press Add secret, then Enter here)" -f $s[0]) | Out-Null
}
if (-not $tauri) { Write-Host "No ${tauriFile}: add TAURI_SIGNING_PRIVATE_KEY by hand (the content of the Windows updater key file)." -ForegroundColor Yellow }
if (-not $token) { Write-Host "No ${tokenFile}: add UPDATE_TOKEN by hand (the same upload token release.ps1 uses)." -ForegroundColor Yellow }
$url = Read-Host 'Last one. Name: UPDATE_BASE_URL   value: the https address of the relay, e.g. https://link.example.com (no slash at the end). Type it here to copy it, then paste it in GitHub'
Set-Clipboard -Value $url.Trim().TrimEnd('/')
Read-Host 'Pasted it in GitHub? Press Enter' | Out-Null
Write-Host 'Done. Tell Claude: the secrets are in.' -ForegroundColor Green

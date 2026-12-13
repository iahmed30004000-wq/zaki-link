# The service mode, end to end on a REAL Windows machine (run by .github/workflows/windows-checks.yml on a throw-away runner, elevated; or by
# hand on a test PC as administrator): install the SYSTEM service with the pre-login host, store the pre-login credentials, let the real
# `zakilink-net.exe` (LocalService) connect to a loopback relay, let a viewer in with the password (and refuse a wrong one), then switch it
# off and uninstall. Everything here is created on this machine and removed at the end; nothing is published or sent anywhere.
#
# What this CANNOT show (needs a real PC with a real sign-in screen): see "ما لا يثبت إلا على ويندوز حقيقي" in docs/STATE.md.
#   -Staged   the folder with the helper build: zakilink-helper.exe, zakilink-net.exe and their .sig (npm run build:helper → src-tauri/resources)
#   -Server   the relay's folder (desklink/server, `npm ci` done)
param(
  [Parameter(Mandatory)][string]$Staged,
  [Parameter(Mandatory)][string]$Server,
  [int]$Port = 18490
)
$ErrorActionPreference = 'Stop'
$svc = 'ZakiLinkHelper'
$installDir = Join-Path $env:ProgramFiles 'Zaki Link Helper'
$dataDir = Join-Path $env:ProgramData 'ZakiLink'
$helper = Join-Path $Staged 'zakilink-helper.exe'
$installed = Join-Path $installDir 'zakilink-helper.exe'
$handoffDir = Join-Path $env:LOCALAPPDATA 'ZakiLink'
$handoff = Join-Path $handoffDir 'prelogin-handoff.json'
$tmp = Join-Path $env:RUNNER_TEMP 'zl-service-e2e'
if (-not $env:RUNNER_TEMP) { $tmp = Join-Path $env:TEMP 'zl-service-e2e' }
$relayUrl = "ws://127.0.0.1:$Port"
$viewer = Join-Path $PSScriptRoot 'service-viewer.mjs'

$script:failed = $false
function Check($ok, $what) { if ($ok) { Write-Host "ok   $what" } else { Write-Host "FAIL $what"; $script:failed = $true } }
# a check that the runner may not be able to show (no console session): reported loudly, never silently, and does not fail the job
function Soft($ok, $what) { if ($ok) { Write-Host "ok   $what" } else { Write-Host "::warning::not shown on this runner: $what"; Write-Host "SOFT $what" } }
function Status { (& $installed --status | Select-Object -First 1 | ConvertFrom-Json) }
function WaitFor([scriptblock]$f, [int]$sec) { $t0 = Get-Date; while (((Get-Date) - $t0).TotalSeconds -lt $sec) { if (& $f) { return $true }; Start-Sleep -Milliseconds 700 }; return $false }
function Writable($path) {
  # does any ordinary-user group get a write right on this path?
  $bad = [Security.AccessControl.FileSystemRights]'WriteData,AppendData,Delete,ChangePermissions,TakeOwnership,DeleteSubdirectoriesAndFiles'
  $acl = Get-Acl -LiteralPath $path
  @($acl.Access | Where-Object { $_.AccessControlType -eq 'Allow' -and $_.IdentityReference.Value -match '(^|\\)(Users|Everyone|Authenticated Users|INTERACTIVE)$' -and (($_.FileSystemRights -band $bad) -ne 0) }).Count -gt 0
}
function Dump {
  Write-Host '--- diagnostics ---'
  try { sc.exe query $svc } catch { }
  try { Get-ChildItem -Force $installDir, $dataDir -ErrorAction SilentlyContinue | ForEach-Object { Write-Host ('  ' + $_.FullName + '  ' + $_.Length) } } catch { }
  try { Get-Process -Name 'zakilink*' -ErrorAction SilentlyContinue | Format-Table Id, ProcessName, SessionId | Out-String | Write-Host } catch { }
  foreach ($f in 'relay.out', 'relay.err') { $p = Join-Path $tmp $f; if (Test-Path $p) { Write-Host "--- $f"; Get-Content $p -Tail 20 } }
  try { Write-Host ((& $installed --status) -join "`n") } catch { }
}

New-Item -ItemType Directory -Force -Path $tmp | Out-Null
$relay = $null
try {
  Check (Test-Path $helper) 'the staged helper exists'
  Check (Test-Path (Join-Path $Staged 'zakilink-net.exe')) 'the staged zakilink-net.exe exists'
  Check ((Get-Item (Join-Path $Staged 'zakilink-net.exe.sig')).Length -gt 100) 'zakilink-net.exe is signed (with this run''s throw-away service key)'
  Check ((Get-Item (Join-Path $Staged 'zakilink-helper.exe.sig')).Length -gt 100) 'zakilink-helper.exe is signed (with this run''s throw-away service key)'
  Check (-not (Get-Service $svc -ErrorAction SilentlyContinue)) 'the service is not there before the test'

  # ---- 1. install (service mode + the net exe) ----
  & $helper --install-service --unattended --with-net
  Check ($LASTEXITCODE -eq 0) 'install-service --unattended --with-net exits 0'
  $s = Get-Service $svc -ErrorAction SilentlyContinue
  Check ($null -ne $s) 'the service exists'
  Check (WaitFor { (Get-Service $svc).Status -eq 'Running' } 30) 'the service is running'
  $st = Status
  Check ($st.installed -eq $true -and $st.running -eq $true) 'status: installed and running'
  Check ($st.trusted -eq $true) 'status: the installed exe is in a trusted (admin-only) place'
  Check ($st.unattended -eq $true) 'status: unattended (service mode) is on'
  Check ($st.net_exe -eq $true) 'status: zakilink-net.exe is installed (its signature verified against the service key)'
  Check ($st.bridge -eq $true) 'status: this build has the screen bridge'
  Check ($st.prelogin -eq $false) 'status: the pre-login switch is OFF after a plain install (off by default)'
  Check (Test-Path (Join-Path $installDir 'zakilink-net.exe')) 'zakilink-net.exe is in the install folder'
  Check (-not (Writable $installDir)) 'ordinary users cannot write into the install folder'
  Check (-not (Writable $installed)) 'ordinary users cannot write the service exe'
  Check (-not (Writable (Join-Path $installDir 'zakilink-net.exe'))) 'ordinary users cannot write zakilink-net.exe'
  Check (-not (Writable $dataDir)) 'ordinary users cannot write the service data folder'
  Check (-not (Test-Path (Join-Path $dataDir 'prelogin.json'))) 'no pre-login credentials exist after a plain install'
  Check (@(Get-Process -Name 'zakilink-net' -ErrorAction SilentlyContinue).Count -eq 0) 'no net process runs while the pre-login switch is off'

  # ---- 2. a loopback relay (the project's own server) ----
  $env:PORT = "$Port"; $env:HOST = '127.0.0.1'; $env:DATA_DIR = Join-Path $tmp 'relay-data'
  $relay = Start-Process -FilePath node -ArgumentList 'server.js' -WorkingDirectory $Server -PassThru -WindowStyle Hidden -RedirectStandardOutput (Join-Path $tmp 'relay.out') -RedirectStandardError (Join-Path $tmp 'relay.err')
  Check (WaitFor { try { (Test-NetConnection 127.0.0.1 -Port $Port -WarningAction SilentlyContinue).TcpTestSucceeded } catch { $false } } 30) 'the loopback relay is listening'

  # ---- 3. store the pre-login credentials (what the app does: a hand-over file in the user's folder, then the elevated helper) ----
  $b = New-Object byte[] 16; [System.Security.Cryptography.RandomNumberGenerator]::Fill($b); $key = -join ($b | ForEach-Object { $_.ToString('x2') })
  $alpha = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789'
  $pw = -join (1..12 | ForEach-Object { $alpha[(Get-Random -Maximum $alpha.Length)] })
  $hostId = Get-Random -Minimum 300000000 -Maximum 399999999
  New-Item -ItemType Directory -Force -Path $handoffDir | Out-Null
  @{ relay = $relayUrl; id = $hostId; key = $key; password = $pw; name = 'CI-LOGIN-SCREEN'; max_sessions = 1 } | ConvertTo-Json -Compress | Set-Content -Path $handoff -Encoding ascii
  & $installed --prelogin-set "--handoff=$handoff"
  Check ($LASTEXITCODE -eq 0) 'prelogin-set exits 0'
  $store = Join-Path $dataDir 'prelogin.json'
  Check (Test-Path $store) 'the pre-login store file exists'
  if (Test-Path $store) {
    $raw = Get-Content $store -Raw
    Check (-not $raw.Contains($pw) -and -not $raw.Contains($key)) 'the password and the key are NOT in the store file in the clear (machine DPAPI)'
    $j = $raw | ConvertFrom-Json
    Check ($j.relay -eq $relayUrl -and $j.id -eq $hostId -and $j.blob.Length -gt 40) 'the store holds the address, the id and an encrypted blob'
    $acl = Get-Acl -LiteralPath $store
    $ids = @($acl.Access | ForEach-Object { $_.IdentityReference.Value })
    Check ($acl.AreAccessRulesProtected) 'the store file inherits nothing from its folder'
    Check (@($ids | Where-Object { $_ -notmatch 'SYSTEM$|Administrators$' }).Count -eq 0 -and @($ids | Where-Object { $_ -match 'SYSTEM$' }).Count -ge 1) 'the store file is readable by SYSTEM and Administrators only'
    Check ($acl.Owner -match 'Administrators$') 'the store file is owned by the Administrators group'
  }
  Check ((Status).prelogin -eq $true) 'status: the pre-login switch is ON now'

  # ---- 4. the real net process (LocalService) comes online by itself, before anybody signs in ----
  $online = WaitFor { (Status).net -eq 'online' } 90
  Check $online "the net process connected to the relay and the service reports it online (status net = '$((Status).net)')"
  $np = @(Get-Process -Name 'zakilink-net' -ErrorAction SilentlyContinue)
  Check ($np.Count -eq 1) 'exactly one zakilink-net process runs'
  if ($np.Count -eq 1) {
    $own = (Get-CimInstance Win32_Process -Filter "ProcessId=$($np[0].Id)" | Invoke-CimMethod -MethodName GetOwner)
    Check ($own.User -match 'LOCAL SERVICE') "the net process runs as LOCAL SERVICE (not SYSTEM, not an admin) — it is: $($own.Domain)\$($own.User)"
  }

  # ---- 5. a viewer (a phone) with the right password gets in; a wrong one does not ----
  $env:ZL_CI_PASSWORD = 'WRONGPASS99'
  $bad = (& node $viewer $relayUrl $hostId x | Select-Object -Last 1 | ConvertFrom-Json)
  Check ($bad.result -eq 'reject' -and $bad.reason -eq 'bad_password') 'a wrong password is rejected'
  $env:ZL_CI_PASSWORD = $pw
  $good = (& node $viewer $relayUrl $hostId x 12 | Select-Object -Last 1 | ConvertFrom-Json)
  Check ($good.result -eq 'accept') 'the right password is accepted'
  Check ($good.perms.control -eq $true -and $good.perms.files -eq $false -and $good.perms.secure -eq $false) 'and gets control only (no files, no secure-desktop keys)'
  Soft ($good.frames -gt 0) "the screen bridge sent pictures to the viewer (got $($good.frames)); the runner may have no console session to capture"
  Remove-Item Env:ZL_CI_PASSWORD -ErrorAction SilentlyContinue
  Check (WaitFor { (Status).net -eq 'online' } 30) 'after the viewer left the host is online again'

  # ---- 6. off by default again ----
  & $installed --prelogin-clear
  Check ($LASTEXITCODE -eq 0) 'prelogin-clear exits 0'
  Check (-not (Test-Path $store)) 'the stored credentials are deleted'
  Check (WaitFor { @(Get-Process -Name 'zakilink-net' -ErrorAction SilentlyContinue).Count -eq 0 } 30) 'the net process is gone'
  $st = Status
  Check ($st.prelogin -eq $false) 'status: the pre-login switch is OFF'
  Check (WaitFor { (Get-Service $svc).Status -eq 'Running' } 30) 'the service itself keeps running'
} catch {
  Write-Host "FAIL unexpected: $($_.Exception.Message)"
  $script:failed = $true
} finally {
  if ($script:failed) { Dump }
  if ($relay -and -not $relay.HasExited) { Stop-Process -Id $relay.Id -Force -ErrorAction SilentlyContinue }
  Remove-Item $handoff -Force -ErrorAction SilentlyContinue
  # ---- 7. uninstall: everything goes ----
  if (Test-Path $installed) { & $installed --uninstall-service | Out-Host }
  elseif (Test-Path $helper) { & $helper --uninstall-service | Out-Host }
  Start-Sleep -Seconds 2
  Check (-not (Get-Service $svc -ErrorAction SilentlyContinue)) 'uninstall: the service is gone'
  Check (-not (Test-Path (Join-Path $dataDir 'prelogin.json'))) 'uninstall: no pre-login credentials left'
  Check (@(Get-Process -Name 'zakilink-net' -ErrorAction SilentlyContinue).Count -eq 0) 'uninstall: no net process left'
  # a running exe cannot be deleted: the helper renames its own running copy to *.removed (by design); nothing else may stay
  Check (-not (Test-Path $installDir) -or @(Get-ChildItem $installDir -Force -ErrorAction SilentlyContinue | Where-Object { $_.Name -notlike '*.removed' }).Count -eq 0) 'uninstall: nothing but a renamed running copy is left in the install folder'
  Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
if ($script:failed) { exit 1 }
Write-Host 'service end-to-end: all checks passed'

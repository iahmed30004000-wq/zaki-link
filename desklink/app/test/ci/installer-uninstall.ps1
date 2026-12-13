# Installer check (run by .github/workflows/windows-checks.yml on a throw-away Windows runner, or by hand on a
# test PC): silent install, "start with Windows" value in place, upgrade keeps it, uninstall removes it, and
# nothing else in the Run key is touched.
#
# The value is written here with the exact text the app writes (autostart.rs: "<exe>" --autostart); the app's
# own write/read/delete is covered by the ignored `autostart_registry` Rust test in the same workflow.
param([Parameter(Mandatory)][string]$Installer)
$ErrorActionPreference = 'Stop'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$dir = Join-Path $env:LOCALAPPDATA 'Zaki Link'
$exe = Join-Path $dir 'zakilink.exe'
$other = 'ZakiLinkCiOther'

function Value($name) { (Get-ItemProperty -Path $run -Name $name -ErrorAction SilentlyContinue).$name }
function Check($ok, $what) { if ($ok) { Write-Host "ok   $what" } else { Write-Host "FAIL $what"; $script:failed = $true } }
$script:failed = $false

if (-not (Test-Path $run)) { New-Item -Path $run -Force | Out-Null }
Remove-ItemProperty -Path $run -Name 'ZakiLink' -ErrorAction SilentlyContinue
Set-ItemProperty -Path $run -Name $other -Value 'C:\Windows\System32\notepad.exe'

Write-Host "installer: $Installer"
Start-Process -FilePath $Installer -ArgumentList '/S' -Wait
Check (Test-Path $exe) "installed $exe"
Check (Test-Path (Join-Path $dir 'uninstall.exe')) 'uninstaller exists'
Check (-not (Test-Path 'C:\Program Files\Zaki Link Helper\zakilink-helper.exe')) 'the SYSTEM helper service was NOT installed by the app installer'
# the helper and the pre-login host's network process ship (with their signatures) next to the app; nothing of them is installed as a service
foreach ($f in 'zakilink-helper.exe', 'zakilink-helper.exe.sig', 'zakilink-net.exe', 'zakilink-net.exe.sig') {
  Check ((Get-ChildItem -Path $dir -Recurse -Filter $f -ErrorAction SilentlyContinue | Select-Object -First 1) -ne $null) "the installer ships $f"
}
if ($script:failed) { Get-ChildItem -Path $dir -Recurse | ForEach-Object { Write-Host ('  ' + $_.FullName) } }
Check (-not (Test-Path 'C:\Program Files\Zaki Link Helper\zakilink-net.exe')) 'zakilink-net.exe was NOT installed by the app installer'

# what "start with Windows" stores
$cmd = '"' + $exe + '" --autostart'
Set-ItemProperty -Path $run -Name 'ZakiLink' -Value $cmd
Check ((Value 'ZakiLink') -eq $cmd) 'Run value present after enabling'

# an upgrade (what the in-app updater does) must keep it
Start-Process -FilePath $Installer -ArgumentList '/S', '/UPDATE' -Wait
Check (Test-Path $exe) 'still installed after the upgrade'
Check ((Value 'ZakiLink') -eq $cmd) 'Run value KEPT by an upgrade'

# uninstall: _?= makes the uninstaller run in place and synchronously (otherwise it copies itself and returns at once)
Start-Process -FilePath (Join-Path $dir 'uninstall.exe') -ArgumentList '/S', "_?=$dir" -Wait
Check (-not (Test-Path $exe)) 'the app files are gone after the uninstall'
Check ($null -eq (Value 'ZakiLink')) 'Run value REMOVED by the uninstall'
Check ((Value $other) -eq 'C:\Windows\System32\notepad.exe') 'other Run values untouched'

Remove-ItemProperty -Path $run -Name $other -ErrorAction SilentlyContinue
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue }
if ($script:failed) { exit 1 }
Write-Host 'installer checks passed'

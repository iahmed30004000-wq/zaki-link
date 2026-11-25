# launch only TEST instances (from the build dir); never touch the installed app the person may be using
param([int]$Count = 1, [string]$Exes = '')   # -Exes "a.exe,b.exe": a binary per instance (old/new compatibility)
function Stop-TestInstances {
  Get-Process zakilink,zakilink-083 -ErrorAction SilentlyContinue | Where-Object { $_.Path -like 'C:\Users\LOQ\dlt\*' } | Stop-Process -Force
  Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*dl-voice*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
}
$exe = 'C:\Users\LOQ\dlt\release\zakilink.exe'
$root = Join-Path $env:TEMP 'dl-voice'
function Start-Instance([int]$i) {
  $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $root "I$i"
  $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$(9222 + $i) --use-fake-device-for-media-stream --use-fake-ui-for-media-stream"
  $mine = if ($Exes) { ($Exes -split ',')[$i] } else { $exe }
  Start-Process $mine | Out-Null
  Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER, Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
}
function Test-Instance([int]$i, [int]$Seconds) {
  for ($n = 0; $n -lt $Seconds; $n++) {
    try { if ((Invoke-RestMethod "http://127.0.0.1:$(9222 + $i)/json" -TimeoutSec 2)[0].title) { return $true } } catch { }
    Start-Sleep 1
  }
  return $false
}
for ($try = 1; $try -le 3; $try++) {
  Stop-TestInstances
  Start-Sleep 3
  Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
  for ($i = 0; $i -lt $Count; $i++) { Start-Instance $i; Start-Sleep 2 }
  $bad = @(0..($Count - 1) | Where-Object { $Count -gt 0 -and -not (Test-Instance $_ 25) })
  if (-not $bad.Count) { break }
  "attempt ${try}: instance(s) $($bad -join ',') did not answer, starting again"
}
Start-Sleep 2
for ($i = 0; $i -lt $Count; $i++) { $port = 9222 + $i; try { 'port {0}: {1}' -f $port, (Invoke-RestMethod "http://127.0.0.1:$port/json")[0].title } catch { "port $port : $($_.Exception.Message)" } }

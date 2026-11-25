# launch only TEST instances (from the build dir); never touch the installed app the person may be using
param([int]$Count = 1, [string]$Exes = '')   # -Exes "a.exe,b.exe": a binary per instance (old/new compatibility)
Get-Process zakilink -ErrorAction SilentlyContinue | Where-Object { $_.Path -like 'C:\Users\LOQ\dlt\*' } | Stop-Process -Force
Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*dl-voice*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep 2
$exe = 'C:\Users\LOQ\dlt\release\zakilink.exe'
$root = Join-Path $env:TEMP 'dl-voice'; Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
for ($i = 0; $i -lt $Count; $i++) {
  $env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $root "I$i"
  $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$(9222 + $i) --use-fake-device-for-media-stream --use-fake-ui-for-media-stream"
  $mine = if ($Exes) { ($Exes -split ',')[$i] } else { $exe }
  Start-Process $mine | Out-Null
  Start-Sleep 2
}
Remove-Item Env:WEBVIEW2_USER_DATA_FOLDER, Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
Start-Sleep 6
for ($i = 0; $i -lt $Count; $i++) { $port = 9222 + $i; try { 'port {0}: {1}' -f $port, (Invoke-RestMethod "http://127.0.0.1:$port/json")[0].title } catch { "port $port : $($_.Exception.Message)" } }

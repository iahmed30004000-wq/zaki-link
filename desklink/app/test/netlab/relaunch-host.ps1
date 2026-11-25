# TEST instances only: kill the test host app (the one whose WebView listens on 9222) without a goodbye,
# wait, and start it again with the SAME profile (same Zaki Link number), like an update or a crash would.
# -Exe: come back as another binary (an update from an older version to a newer one).
param([int]$Down = 6, [string]$Exe = '')
$c = Get-NetTCPConnection -LocalPort 9222 -State Listen | Select-Object -First 1
$app = (Get-CimInstance Win32_Process -Filter "ProcessId=$($c.OwningProcess)").ParentProcessId
$p = Get-Process -Id $app
if ($p.Path -notlike 'C:\Users\LOQ\dlt\*') { throw "refusing to kill $($p.Path)" }
$back = if ($Exe) { $Exe } else { $p.Path }
Stop-Process -Id $app -Force
Start-Sleep -Seconds $Down
$env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $env:TEMP 'dl-voice\I0'
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9222'
Start-Process $back | Out-Null
Start-Sleep -Seconds 6
'host app killed and restarted after ' + $Down + ' s as ' + $back

# Win32 helper for selfclick.mjs: looks at TEST instances only (exe under C:\Users\LOQ\dlt\).
#   idle                      seconds since the last mouse/keyboard input
#   info <port>               the test window of the instance whose WebView listens on <port>: rect + title-bar points
#   at <x> <y>                pid owning the top window under a screen point
#   show <hwnd> top|min|restore
#   up                        release the left mouse button (safety net)
#   cursor [x y]              read / set the real pointer
param([string]$Op, [string]$A = '', [string]$B = '')
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] public struct LASTINPUTINFO { public uint cbSize; public uint dwTime; }
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool GetLastInputInfo(ref LASTINPUTINFO p);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint f, uint t, out IntPtr res);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT p);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint f);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int cx, int cy, uint f);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
}
'@
[void][W]::SetProcessDPIAware()
switch ($Op) {
  'idle' { $l = New-Object W+LASTINPUTINFO; $l.cbSize = 8; [void][W]::GetLastInputInfo([ref]$l); [math]::Round((([uint32][Environment]::TickCount) - $l.dwTime) / 1000, 1) }
  'info' {
    # the WebView2 started with this debugging port is a child of the test app
    $wv = Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like "*--remote-debugging-port=$A *" -or $_.CommandLine -like "*--remote-debugging-port=$A" -or $_.CommandLine -like "*--remote-debugging-port=$A`"*" }
    $p = $null; foreach ($c in $wv) { $q = Get-Process -Id $c.ParentProcessId -ErrorAction SilentlyContinue; if ($q -and $q.Path -like 'C:\Users\LOQ\dlt\*') { $p = $q; break } }
    if (-not $p) { '{}'; break }
    $h = $p.MainWindowHandle; $r = New-Object W+RECT; [void][W]::GetWindowRect($h, [ref]$r)
    $min = $null; $cap = $null; $max = $null; $close = $null
    $iconic = [W]::IsIconic($h)
    if (-not $iconic) {
      foreach ($dy in 18, 24, 14) {
        for ($x = $r.L + 40; $x -lt $r.R - 4; $x += 6) {
          $y = $r.T + $dy; $res = [IntPtr]::Zero
          [void][W]::SendMessageTimeout($h, 0x84, [IntPtr]::Zero, [IntPtr](($y -shl 16) -bor ($x -band 0xFFFF)), 2, 500, [ref]$res)
          if ($res.ToInt64() -eq 8 -and -not $min) { $min = @(($x + 12), $y) }
          if ($res.ToInt64() -eq 2 -and -not $cap -and $x -gt $r.L + 200) { $cap = @($x, $y) }
          if ($res.ToInt64() -eq 9 -and -not $max) { $max = @(($x + 12), $y) }
          if ($res.ToInt64() -eq 20 -and -not $close) { $close = @(($x + 12), $y) }
        }
        if ($min -and $cap) { break }
      }
    }
    @{ pid = $p.Id; hwnd = $h.ToInt64(); rect = @($r.L, $r.T, $r.R, $r.B); min = $min; max = $max; close = $close; caption = $cap; iconic = $iconic; zoomed = [W]::IsZoomed($h) } | ConvertTo-Json -Compress
  }
  'at' { $pt = New-Object W+POINT; $pt.X = [int]$A; $pt.Y = [int]$B; $h = [W]::GetAncestor([W]::WindowFromPoint($pt), 2); $o = [uint32]0; [void][W]::GetWindowThreadProcessId($h, [ref]$o); $o }
  'show' {
    $h = [IntPtr][int64]$A
    # system commands, not ShowWindow: a process's first ShowWindow call can be overridden by how it was started
    if ($B -eq 'min') { [void][W]::PostMessage($h, 0x112, [IntPtr]0xF020, [IntPtr]::Zero) }
    elseif ($B -eq 'restore') { [void][W]::PostMessage($h, 0x112, [IntPtr]0xF120, [IntPtr]::Zero) }
    else { [void][W]::SetWindowPos($h, [IntPtr](-1), 200, 80, 0, 0, 0x0001) }   # topmost, moved, size kept
    'ok'
  }
  'post' {   # "<hit>,<x>,<y>,down|up": a title-bar press / release posted to one test window; the pointer stays put
    $h = [IntPtr][int64]$A; $q = $B.Split(','); $l = [IntPtr](([int]$q[2] -shl 16) -bor ([int]$q[1] -band 0xFFFF))
    if ($q[3] -eq 'down') { [void][W]::PostMessage($h, 0xA1, [IntPtr][int]$q[0], $l) }
    else { [void][W]::PostMessage($h, 0x202, [IntPtr]::Zero, [IntPtr]::Zero); [void][W]::PostMessage($h, 0xA2, [IntPtr][int]$q[0], $l) }
    'ok'
  }
  'syscommand' { [void][W]::PostMessage([IntPtr][int64]$A, 0x112, [IntPtr][int]$B, [IntPtr]::Zero); 'ok' }
  'up' { [W]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); 'ok' }
  'cursor' { if ($A) { [void][W]::SetCursorPos([int]$A, [int]$B) }; $pt = New-Object W+POINT; [void][W]::GetCursorPos([ref]$pt); "$($pt.X) $($pt.Y)" }
}

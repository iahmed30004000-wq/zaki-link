# Parses PowerShell files with PowerShell's own parser and fails on any parse error (the class of mistake that only shows when the
# script runs: e.g. "...$cur: nothing..." inside a double-quoted string, which PowerShell reads as a drive-qualified variable).
# Usage: pwsh -NoProfile -File Parse-PowerShell.ps1 <file> [<file> ...]
param([Parameter(Mandatory = $true, ValueFromRemainingArguments = $true)][string[]]$Files)
$bad = 0
foreach ($f in $Files) {
  $tokens = $null
  $errors = $null
  [void][System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path -LiteralPath $f).Path, [ref]$tokens, [ref]$errors)
  foreach ($e in $errors) {
    $bad++
    '{0}:{1}:{2}: {3}' -f $f, $e.Extent.StartLineNumber, $e.Extent.StartColumnNumber, $e.Message
  }
}
if ($bad -gt 0) { Write-Host "$bad PowerShell parse error(s)"; exit 1 }
Write-Host "$($Files.Count) PowerShell file(s) parse cleanly"

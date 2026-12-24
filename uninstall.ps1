# Gives Win+V and Win+E back to WinRust and removes the mods. Saved pins stay in pins.dat until you delete the folder.
$to = "$env:USERPROFILE\WinRust-Clipboard"
$wr = "$env:APPDATA\WinRust"
if (Test-Path "$to\ClipPins.exe") { & "$to\ClipPins.exe" --quit }
Remove-Item "$wr\mods\clip-pins.txt", "$wr\mods\win-e.txt" -ErrorAction SilentlyContinue
$f = "$wr\shortcuts.txt"
if (Test-Path $f) {
  $keep = @(Get-Content $f -Encoding UTF8 | Where-Object { $_ -notmatch '^\s*(topbar\.clipboard|shell\.open_files)\s*=\s*none\s*$' })
  if ($keep.Count) { [IO.File]::WriteAllLines($f, [string[]]$keep) } else { Remove-Item $f }
}
'REMOVED. Sign out and back in to finish.'

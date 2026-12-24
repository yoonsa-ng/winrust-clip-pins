# Installs the Win+V clipboard panel and the Win+E fix as WinRust mods. No admin rights needed. Undo: uninstall.ps1
$ErrorActionPreference = 'Stop'
$to = "$env:USERPROFILE\WinRust-Clipboard"
$wr = "$env:APPDATA\WinRust"
New-Item -ItemType Directory -Force $to, "$wr\mods" | Out-Null
if (Test-Path "$to\ClipPins.exe") { & "$to\ClipPins.exe" --quit; Start-Sleep 1 }
Copy-Item "$PSScriptRoot\ClipPins.exe", "$PSScriptRoot\uninstall.ps1" $to -Force

[IO.File]::WriteAllText("$wr\mods\clip-pins.txt", "# Win+V clipboard panel with unlimited pins`nstartup Clipboard pins = `"$to\ClipPins.exe`"`ncommand Clipboard pins = `"$to\ClipPins.exe`" --show`n")
[IO.File]::WriteAllText("$wr\mods\win-e.txt", "# Win+E opens the WinRust file manager`nhotkey Win+E = `"$env:ProgramFiles\rust-explorer\rust-explorer.exe`" shell:MyComputerFolder`n")

# WinRust lets go of its own Win+V and Win+E; every other line of the file stays
$f = "$wr\shortcuts.txt"
$lines = @()
if (Test-Path $f) { Copy-Item $f "$f.before-clip-pins" -Force; $lines = @(Get-Content $f -Encoding UTF8 | Where-Object { $_ -notmatch '^\s*(topbar\.clipboard|shell\.open_files)\s*=' }) }
[IO.File]::WriteAllLines($f, [string[]]($lines + 'topbar.clipboard = none' + 'shell.open_files = none'))
Add-Type 'using System; using System.Runtime.InteropServices; public static class WR { [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int RegisterWindowMessage(string s); [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,int m,IntPtr w,IntPtr l); }'
[void][WR]::PostMessage([IntPtr]0xFFFF, [WR]::RegisterWindowMessage('WinRustShortcutsChanged'), [IntPtr]::Zero, [IntPtr]::Zero)

Start-Process "$to\ClipPins.exe"
Start-Sleep 3
Get-Content "$to\log.txt" -Tail 3
'INSTALLED'

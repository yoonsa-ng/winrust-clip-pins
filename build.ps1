# Builds ClipPins.exe next to this script. Needs Rust 1.88 or newer (rustup.rs).
$ErrorActionPreference = 'Stop'
cargo build --release --manifest-path "$PSScriptRoot\Cargo.toml" --target-dir "$env:TEMP\clip-pins-target"
if ($LASTEXITCODE) { exit 1 }
Copy-Item "$env:TEMP\clip-pins-target\release\ClipPins.exe" $PSScriptRoot -Force

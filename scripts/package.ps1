# Builds the player and packs it for other computers: dist\demosight-v0.1.0.zip
param([string]$Label = "v0.1.0")
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"

# crt-static: the player must start on computers without the Visual C++ runtime.
# remap-path-prefix: the folders of the computer that builds must not end up in the program.
$sep = [string][char]0x1f
$env:CARGO_ENCODED_RUSTFLAGS = @(
  "-Ctarget-feature=+crt-static",
  "--remap-path-prefix=$env:USERPROFILE=home",
  "--remap-path-prefix=$root=demosight"
) -join $sep
$target = Join-Path $root "target\package"
cargo build -p demosight-app --bin demosight --release --locked --target-dir $target
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$name = "demosight-$Label"
$dist = Join-Path $root "dist\$name"
if (Test-Path -LiteralPath $dist) { Remove-Item -LiteralPath $dist -Recurse -Force }
$licenses = Join-Path $dist "licenses"
New-Item -ItemType Directory -Path $licenses -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $target "release\demosight.exe") -Destination $dist
Copy-Item -Path (Join-Path $root "docs\release\*.txt") -Destination $dist
Copy-Item -LiteralPath (Join-Path $root "LICENSE") -Destination $licenses
Copy-Item -LiteralPath (Join-Path $root "THIRD-PARTY-NOTICES.md") -Destination $licenses
Copy-Item -Path (Join-Path $root "crates\demosight-app\assets\fonts\OFL-*.txt") -Destination $licenses
Copy-Item -LiteralPath (Join-Path $root "vendor\heatel\LICENSE") -Destination (Join-Path $licenses "heatel-LICENSE")
Copy-Item -LiteralPath (Join-Path $root "vendor\heatel\THIRD-PARTY-NOTICES") -Destination (Join-Path $licenses "heatel-THIRD-PARTY-NOTICES")

$zip = Join-Path $root "dist\$name.zip"
if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
Compress-Archive -LiteralPath $dist -DestinationPath $zip
Get-ChildItem -LiteralPath $dist -Recurse -File | Select-Object Name, Length
# Not Get-FileHash: Windows PowerShell does not find it when PowerShell 7 started it.
$sha = [Security.Cryptography.SHA256]::Create().ComputeHash([IO.File]::ReadAllBytes($zip))
"$zip"
"SHA256 $([BitConverter]::ToString($sha).Replace('-', '').ToLowerInvariant())"

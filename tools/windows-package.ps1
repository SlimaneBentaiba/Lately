# Packages the release Windows desktop build into a zip file.
# Windows-only helper used by the Windows CI workflows.
# Usage (from the project root):
#   pwsh -NoProfile -File tools/windows-package.ps1 -ZipName lately-windows-desktop.zip
param(
  [string]$ZipName = "lately-windows-desktop.zip"
)

$ErrorActionPreference = "Stop"
$exe = Get-ChildItem -Path "target/dx" -Recurse -File -Filter "lately.exe" |
  Where-Object { $_.FullName -match "\\release\\windows\\app\\lately\.exe$" } |
  Select-Object -First 1
if (-not $exe) {
  $exe = Get-ChildItem -Path "target/dx" -Recurse -File -Filter "*.exe" |
    Where-Object { $_.FullName -match "\\release\\" -and $_.FullName -notmatch "setup" } |
    Select-Object -First 1
}
if (-not $exe) { throw "Release exe not found under target/dx" }
Write-Host "Exe: $($exe.FullName)"

$assets = Join-Path $exe.DirectoryName "assets"
if (-not (Test-Path $assets)) { throw "Assets folder not found next to exe: $assets" }

$stage = "dist/windows"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item $exe.FullName (Join-Path $stage "lately.exe")
Copy-Item -Recurse $assets (Join-Path $stage "assets")

$zip = Join-Path "dist" $ZipName
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip
Get-ChildItem $stage | Select-Object Name, Length | Format-Table
Get-Item $zip | Select-Object FullName, Length

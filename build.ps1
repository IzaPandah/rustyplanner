# Compila e crea l'installer in dist. Serve Inno Setup 6 (winget install JRSoftware.InnoSetup).
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
# Il percorso della cartella utente non deve finire dentro i programmi.
cargo build --release -p planner -p planner-mcp --config "target.x86_64-pc-windows-msvc.rustflags=['--remap-path-prefix=$env:USERPROFILE=~']"
if ($LASTEXITCODE -ne 0) { exit 1 }
$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 non trovato' }
$target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
& $iscc /Q "/DProgrammi=$target\release" installer\planner.iss
if ($LASTEXITCODE -ne 0) { exit 1 }
Get-ChildItem dist | Select-Object Name, @{n='MB'; e={[math]::Round($_.Length / 1MB, 1)}}

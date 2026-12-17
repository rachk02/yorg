# Compile Yorg en mode release et l'installe dans %LOCALAPPDATA%\Yorg, avec un raccourci
# dans le menu Démarrer. A lancer depuis la racine du dépôt : .\scripts\installer.ps1
$ErrorActionPreference = 'Stop'
$racine = Split-Path $PSScriptRoot -Parent
Set-Location $racine

cargo build --release
if ($LASTEXITCODE -ne 0) { throw "La compilation a échoué." }

$dest = Join-Path $env:LOCALAPPDATA 'Yorg'
New-Item -ItemType Directory $dest -Force | Out-Null

# Yorg en cours d'exécution : on le ferme pour remplacer les fichiers.
Get-Process Yorg, visualiseur -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

Copy-Item target\release\Yorg.exe (Join-Path $dest 'Yorg.exe') -Force
Copy-Item target\release\visualiseur.exe (Join-Path $dest 'visualiseur.exe') -Force
Copy-Item assets\icones\LICENCE-lucide.txt (Join-Path $dest 'LICENCE-lucide.txt') -Force

$menu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Yorg.lnk'
$ws = New-Object -ComObject WScript.Shell
$lien = $ws.CreateShortcut($menu)
$lien.TargetPath = Join-Path $dest 'Yorg.exe'
$lien.WorkingDirectory = $dest
$lien.Save()

Write-Host "Yorg est installé dans $dest"
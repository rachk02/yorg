# Crée la clé qui signe les mises à jour de Yorg. À faire une seule fois, par le responsable du projet.
#   .\scripts\cle.ps1
# La clé privée est chiffrée avec votre phrase secrète et reste sur ce PC, hors du dépôt.
# La clé publique est ajoutée à packaging\cle-publique.txt, qui se partage sans risque.
param([string]$Dossier = "$env:USERPROFILE\.yorg", [string]$Publique = '', [string]$PhraseEssai = '')
$ErrorActionPreference = 'Stop'
if (-not $Publique) { $Publique = Join-Path (Split-Path $PSScriptRoot -Parent) 'packaging\cle-publique.txt' }
$fichier = Join-Path $Dossier 'cle-signature.txt'
if (Test-Path $fichier) { throw "Une clé existe déjà : $fichier. Elle n'est jamais remplacée par ce script." }

function Lire($invite) {
    $s = Read-Host $invite -AsSecureString
    [Runtime.InteropServices.Marshal]::PtrToStringUni([Runtime.InteropServices.Marshal]::SecureStringToGlobalAllocUnicode($s))
}
if ($PhraseEssai) { $phrase = $PhraseEssai } else {
    Write-Host "Choisissez une phrase secrète longue (12 caractères au moins). Elle sera demandée à chaque publication."
    Write-Host "Personne ne pourra la retrouver à votre place : notez-la en lieu sûr."
    $phrase = Lire 'Phrase secrète'
    if ($phrase.Length -lt 12) { throw 'Phrase trop courte.' }
    if ($phrase -cne (Lire 'La même, encore une fois')) { throw 'Les deux phrases sont différentes.' }
}

$cle = New-Object Security.Cryptography.ECDsaCng 256
$p = $cle.ExportParameters($true)
$sel = New-Object byte[] 16; $iv = New-Object byte[] 16
$hasard = [Security.Cryptography.RandomNumberGenerator]::Create(); $hasard.GetBytes($sel); $hasard.GetBytes($iv)
$tours = 300000
$derive = New-Object Security.Cryptography.Rfc2898DeriveBytes ([Text.Encoding]::UTF8.GetBytes($phrase)), $sel, $tours, ([Security.Cryptography.HashAlgorithmName]::SHA256)
$aes = [Security.Cryptography.Aes]::Create(); $aes.Key = $derive.GetBytes(32); $aes.IV = $iv
$chiffre = $aes.CreateEncryptor().TransformFinalBlock($p.D, 0, 32)
$mac = New-Object Security.Cryptography.HMACSHA256 (, $derive.GetBytes(32))
$sceau = $mac.ComputeHash([byte[]]($sel + $iv + $chiffre))
$xy = [Convert]::ToBase64String([byte[]]($p.Q.X + $p.Q.Y))
$b = { param($o) [Convert]::ToBase64String($o) }

New-Item -ItemType Directory $Dossier -Force | Out-Null
$texte = "yorg-cle 1`ntours=$tours`nsel=$(& $b $sel)`niv=$(& $b $iv)`nchiffre=$(& $b $chiffre)`nsceau=$(& $b $sceau)`npublique=$xy`n"
[IO.File]::WriteAllText($fichier, $texte)
$avant = if (Test-Path $Publique) { [IO.File]::ReadAllText($Publique) } else { '' }
[IO.File]::WriteAllText($Publique, $avant + $xy + "`n")

Write-Host "Clé créée." -ForegroundColor Green
Write-Host "  Privée (à garder)    : $fichier"
Write-Host "  Publique (à envoyer) : $Publique"
Write-Host "Copiez le fichier privé sur une clé USB rangée ailleurs. Sans lui, les Yorg déjà installés ne pourront plus se mettre à jour."

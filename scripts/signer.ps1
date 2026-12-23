# Signe une version déjà publiée sur GitHub : c'est ce qui la propose aux Yorg installés.
#   .\scripts\signer.ps1 0.1.0-rc.2
# Tant qu'une version n'est pas signée, aucun Yorg ne la propose : essayez-la d'abord.
param([Parameter(Mandatory)][string]$Version, [string]$Dossier = '', [string]$Cle = "$env:USERPROFILE\.yorg\cle-signature.txt", [string]$PhraseEssai = '', [securestring]$Phrase, [switch]$VerifierPhrase)
$ErrorActionPreference = 'Stop'
if ($Version -notmatch '^0\.[0-9]\.\d+(-(beta|rc)\.\d+)?$') { throw "Numéro refusé : $Version (docs/versions.md)." }
if (-not (Test-Path $Cle)) { throw "Clé introuvable : $Cle. Créez-la une fois avec .\scripts\cle.ps1" }

# La clé d'abord : une phrase fausse arrête tout avant le moindre téléchargement.
$m = @{}; Get-Content $Cle | Where-Object { $_ -match '^(\w+)=(.+)$' } | ForEach-Object { $a, $b = $_ -split '=', 2; $m[$a] = $b }
$o = { param($n) , [Convert]::FromBase64String($m[$n]) }
if ($PhraseEssai) { $texte = $PhraseEssai } else {
    if (-not $Phrase) { $Phrase = Read-Host 'Phrase secrète' -AsSecureString }
    $texte = [Runtime.InteropServices.Marshal]::PtrToStringUni([Runtime.InteropServices.Marshal]::SecureStringToGlobalAllocUnicode($Phrase))
}
[byte[]]$sel = & $o 'sel'; [byte[]]$iv = & $o 'iv'; [byte[]]$chiffre = & $o 'chiffre'; [byte[]]$xy = & $o 'publique'
$derive = New-Object Security.Cryptography.Rfc2898DeriveBytes ([Text.Encoding]::UTF8.GetBytes($texte)), $sel, ([int]$m['tours']), ([Security.Cryptography.HashAlgorithmName]::SHA256)
$aes = [Security.Cryptography.Aes]::Create(); $aes.Key = $derive.GetBytes(32); $aes.IV = $iv
$mac = New-Object Security.Cryptography.HMACSHA256 (, $derive.GetBytes(32))
if ([Convert]::ToBase64String($mac.ComputeHash([byte[]]($sel + $iv + $chiffre))) -cne $m['sceau']) { throw 'Phrase secrète incorrecte.' }
$connues = Join-Path (Split-Path $PSScriptRoot -Parent) 'packaging\cle-publique.txt'
if (-not $Dossier -and -not (Select-String -Path $connues -SimpleMatch $m['publique'] -Quiet)) { throw "Cette clé n'est pas dans packaging\cle-publique.txt : aucun Yorg n'accepterait la signature." }
if ($VerifierPhrase) { Write-Host 'Phrase secrète correcte.'; return }

# $Dossier sert aux essais : les fichiers y sont déjà, et rien n'est envoyé.
$local = [bool]$Dossier
$setup = "yorg-$Version-windows-x64-setup.exe"; $notes = "yorg-$Version-notes.md"
if (-not $local) {
    $Dossier = Join-Path ([IO.Path]::GetTempPath()) "yorg-signer-$Version"
    if (Test-Path $Dossier) { Remove-Item $Dossier -Recurse -Force }
    New-Item -ItemType Directory $Dossier | Out-Null
    gh release download "v$Version" --repo rachk02/yorg --dir $Dossier --pattern $setup --pattern $notes --pattern SHA256SUMS
    if ($LASTEXITCODE -ne 0) { throw 'Téléchargement impossible : la version est-elle publiée ?' }
}
function Empreinte($f) { (Get-FileHash (Join-Path $Dossier $f) -Algorithm SHA256).Hash.ToLower() }
$h = Empreinte $setup
if (-not $local -and -not (Select-String -Path (Join-Path $Dossier 'SHA256SUMS') -SimpleMatch "$h  $setup" -Quiet)) { throw "L'installateur ne correspond pas à SHA256SUMS." }
$taille = (Get-Item (Join-Path $Dossier $setup)).Length
$avis = "yorg-maj 1`nversion=$Version`nfichier=$setup`ntaille=$taille`nsha256=$h`nnotes=$(Empreinte $notes)`n"
Write-Host "Version à signer :"; Write-Host $avis

$p = New-Object Security.Cryptography.ECParameters
$p.Curve = [Security.Cryptography.ECCurve+NamedCurves]::nistP256
$q = New-Object Security.Cryptography.ECPoint; $q.X = $xy[0..31]; $q.Y = $xy[32..63]; $p.Q = $q
$p.D = $aes.CreateDecryptor().TransformFinalBlock($chiffre, 0, $chiffre.Length)
$ec = [Security.Cryptography.ECDsa]::Create($p)
$octets = [Text.Encoding]::UTF8.GetBytes($avis)
$signature = $ec.SignData($octets, [Security.Cryptography.HashAlgorithmName]::SHA256)
if (-not $ec.VerifyData($octets, $signature, [Security.Cryptography.HashAlgorithmName]::SHA256)) { throw 'La signature ne se vérifie pas.' }
$fa = Join-Path $Dossier "yorg-$Version-maj.txt"; $fs = Join-Path $Dossier "yorg-$Version-maj.sig"
[IO.File]::WriteAllBytes($fa, $octets); [IO.File]::WriteAllText($fs, [Convert]::ToBase64String($signature) + "`n")
if ($local) { Write-Host "Signé dans $Dossier"; return }

# L'avis d'abord : la signature, envoyée en dernier, ouvre la mise à jour.
foreach ($f in $fa, $fs) { gh release upload "v$Version" $f --repo rachk02/yorg --clobber; if ($LASTEXITCODE -ne 0) { throw "Envoi de $f refusé." } }
Remove-Item $Dossier -Recurse -Force
Write-Host "La version $Version est maintenant proposée aux Yorg installés." -ForegroundColor Green

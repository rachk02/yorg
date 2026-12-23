# Publie la version de Cargo.toml et la signe, en une seule commande.
#   .\scripts\publier.ps1               publie, attend GitHub, vérifie et signe
#   .\scripts\publier.ps1 -SansSigner   publie seulement : personne ne la reçoit avant la signature
#   .\scripts\publier.ps1 -Controle     dit ce qui serait fait, sans rien envoyer
# Arrêté en route ? Relancez-le : il reprend où il en était.
# La clé et la phrase secrète ne quittent jamais ce PC.
param([switch]$SansSigner, [switch]$Controle, [string]$Cle = "$env:USERPROFILE\.yorg\cle-signature.txt")
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$depot = 'rachk02/yorg'
function Dire($t) { Write-Host "[$(Get-Date -Format HH:mm)] $t" }

$version = [regex]::Match([IO.File]::ReadAllText("$PWD\Cargo.toml"), '(?m)^version = "([^"]+)"').Groups[1].Value
if ($version -notmatch '^0\.[0-9]\.\d+(-(beta|rc)\.\d+)?$') { throw "Numéro refusé : $version (docs/versions.md)." }
$tag = "v$version"
git fetch -q origin --tags
if ($LASTEXITCODE -ne 0) { throw 'GitHub est injoignable.' }
$publiee = [bool](git ls-remote --tags origin "refs/tags/$tag")
$signee = $false
if ($publiee) {
    $t = gh release view $tag --repo $depot --json assets 2>$null
    if ($LASTEXITCODE -eq 0) { $signee = ($t | ConvertFrom-Json).assets.name -contains "yorg-$version-maj.sig" }
}
if ($signee) { Dire "Yorg $version est déjà publiée et signée."; return }

if (-not $publiee) {
    if ((git rev-parse --abbrev-ref HEAD) -ne 'main') { throw 'Placez-vous sur la branche main.' }
    if (git status --porcelain) { throw 'Des fichiers ne sont pas enregistrés dans git : faites le commit d''abord.' }
    if ((git rev-parse HEAD) -ne (git rev-parse origin/main)) { throw 'main et GitHub sont différents : envoyez ou récupérez les commits d''abord.' }
    $j = [IO.File]::ReadAllText("$PWD\CHANGELOG.md")
    $m = [regex]::Match($j, "(?m)^## $([regex]::Escape($version))\b(.*)$")
    if (-not $m.Success) { throw "CHANGELOG.md n'a pas de rubrique $version." }
    if ($m.Groups[1].Value -match 'à venir') { throw "Dans CHANGELOG.md, la rubrique $version est encore « à venir »." }
}
$suite = @(); if (-not $publiee) { $suite += 'publier' }; if (-not $SansSigner) { $suite += 'signer' }
if (-not $suite) { Dire "Yorg $version est déjà publiée, sans signature."; return }
Dire "Yorg $version : $($suite -join ', puis ')."

# La phrase d'abord : une faute de frappe se voit tout de suite, pas après vingt minutes.
if (-not $SansSigner) {
    $phrase = Read-Host 'Phrase secrète' -AsSecureString
    & "$PSScriptRoot\signer.ps1" $version -Cle $Cle -Phrase $phrase -VerifierPhrase
}
if ($Controle) { Dire 'Contrôle terminé : rien n''a été envoyé.'; return }

function Attendre($flux, $commit, $quoi) {
    Dire "$quoi..."
    $fin = (Get-Date).AddMinutes(60)
    while ((Get-Date) -lt $fin) {
        $r = gh run list --repo $depot --workflow $flux --commit $commit --limit 1 --json status,conclusion,url 2>$null
        $r = if ($LASTEXITCODE -eq 0 -and $r) { @($r | ConvertFrom-Json)[0] }
        if ($r.status -eq 'completed') {
            if ($r.conclusion -ne 'success') { throw "$quoi : échec. Détails : $($r.url)" }
            return
        }
        Start-Sleep 20
    }
    throw "$quoi : toujours pas fini après une heure. Relancez ce script plus tard, il reprendra."
}
if (-not $publiee) {
    $commit = git rev-parse HEAD
    Attendre 'compilation.yml' $commit 'Vérification du code par GitHub'
    if (-not (git tag -l $tag)) { git tag $tag $commit }
    if ((git rev-list -n 1 $tag) -ne $commit) { throw "L'étiquette $tag existe déjà ici, sur un autre commit." }
    git push -q origin $tag
    if ($LASTEXITCODE -ne 0) { throw "L'étiquette $tag n'a pas pu être envoyée." }
}
Attendre 'publication.yml' (git rev-list -n 1 $tag) 'Fabrication et publication par GitHub (10 à 15 minutes)'
Dire "Publiée : https://github.com/$depot/releases/tag/$tag"
if ($SansSigner) { Dire 'Pas encore signée. Après votre essai, relancez ce script sans -SansSigner.'; return }
& "$PSScriptRoot\signer.ps1" $version -Cle $Cle -Phrase $phrase
# Change le numéro de version de Yorg en respectant docs/versions.md.
# Usage : .\scripts\version.ps1 afficher | fonction | correctif | beta | rc | finale
param([Parameter(Mandatory)][ValidateSet('afficher','fonction','correctif','beta','rc','finale')][string]$etape)
$ErrorActionPreference = 'Stop'
$racine = Split-Path $PSScriptRoot -Parent
$cargo = Join-Path $racine 'Cargo.toml'
$texte = [IO.File]::ReadAllText($cargo)
$m = [regex]::Match($texte, '(?m)^version = "(\d+)\.(\d+)\.(\d+)(?:-(beta|rc)\.(\d+))?"')
if (-not $m.Success) { throw "Numéro de version introuvable dans Cargo.toml." }
$maj = [int]$m.Groups[1].Value; $min = [int]$m.Groups[2].Value; $cor = [int]$m.Groups[3].Value
$pre = $m.Groups[4].Value; $n = if ($m.Groups[5].Success) { [int]$m.Groups[5].Value } else { 0 }
$actuel = "$maj.$min.$cor" + $(if ($pre) { "-$pre.$n" } else { '' })

function Refus($msg) { Write-Host "Refusé : $msg" -ForegroundColor Red; exit 1 }

switch ($etape) {
    'afficher' { Write-Host "Version actuelle : $actuel"; exit 0 }
    'fonction' {
        if ($pre) { Refus "la version $actuel n'est pas terminée. Utilise 'rc' ou 'finale' d'abord." }
        if ($min + 1 -gt 9) { Refus "Yorg ne dépasse jamais 0.9.x : il n'y aura pas de 0.10 (voir docs/versions.md)." }
        $nouveau = "0.$($min + 1).0-beta.1"
    }
    'correctif' {
        if ($pre) { Refus "la version $actuel n'est pas terminée. Utilise 'rc' ou 'finale' d'abord." }
        $nouveau = "0.$min.$($cor + 1)-rc.1"
    }
    'beta' {
        if ($pre -ne 'beta') { Refus "on ne peut ajouter une bêta qu'à une version déjà en bêta ($actuel)." }
        $nouveau = "0.$min.$cor-beta.$($n + 1)"
    }
    'rc' {
        if ($pre -eq 'beta') { $nouveau = "0.$min.$cor-rc.1" }
        elseif ($pre -eq 'rc') { $nouveau = "0.$min.$cor-rc.$($n + 1)" }
        else { Refus "$actuel est déjà définitive. Commence par 'fonction' ou 'correctif'." }
    }
    'finale' {
        if ($pre -ne 'rc') { Refus "une version définitive passe d'abord par une candidate (rc). Version actuelle : $actuel." }
        $nouveau = "0.$min.$cor"
    }
}

# Cargo.toml (numéro de l'espace de travail, repris par toutes les crates)
$texte = $texte.Remove($m.Index, $m.Length).Insert($m.Index, "version = `"$nouveau`"")
[IO.File]::WriteAllText($cargo, $texte, [Text.UTF8Encoding]::new($false))

# Cargo.lock : les trois crates de Yorg
$lock = Join-Path $racine 'Cargo.lock'
if (Test-Path $lock) {
    $l = [IO.File]::ReadAllText($lock)
    foreach ($c in 'accueil', 'lecteur', 'yorg-commun') {
        $l = [regex]::Replace($l, "(name = `"$c`"\r?\nversion = `")[^`"]+`"", "`${1}$nouveau`"")
    }
    [IO.File]::WriteAllText($lock, $l, [Text.UTF8Encoding]::new($false))
}

# CHANGELOG.md : rubrique de la nouvelle version, si elle manque
$journal = Join-Path $racine 'CHANGELOG.md'
$j = [IO.File]::ReadAllText($journal)
if ($j -notmatch "(?m)^## $([regex]::Escape($nouveau))\b") {
    $j = $j -replace '(?m)^(# .+\r?\n)', "`$1`n## $nouveau (à venir)`n`n- À compléter.`n"
    [IO.File]::WriteAllText($journal, $j, [Text.UTF8Encoding]::new($false))
}

Write-Host "Version : $actuel -> $nouveau" -ForegroundColor Green
Write-Host "Ensuite : compléter CHANGELOG.md, puis"
Write-Host "  git commit -am `"Version $nouveau`""
Write-Host "  git tag v$nouveau"
Write-Host "  git push origin main v$nouveau"
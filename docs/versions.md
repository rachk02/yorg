# Numérotation des versions de Yorg

Yorg avance doucement. Les numéros restent petits et ne s'emballent pas.

## Règles

- Forme : `0.MINEUR.CORRECTIF`, par exemple `0.1.0`, `0.1.3`, `0.4.0`.
- Le premier chiffre reste **0**.
- Le chiffre MINEUR va de 0 à **9** : Yorg ne dépasse jamais `0.9.x`. Il n'y aura pas de `0.10`.
- Le CORRECTIF augmente pour chaque série de corrections, sans nouvelle fonction.
- La première version publique est `0.1.0`.

Ces règles ne sont pas une simple convention : la compilation **échoue** si le numéro de
`Cargo.toml` les enfreint (vérification dans `crates/commun/src/lib.rs`), et la publication
refuse une étiquette qui ne correspond pas au numéro de `Cargo.toml`.

## Étapes d'une version

| Étape | Exemple | Sens | Sur GitHub |
| --- | --- | --- | --- |
| Bêta | `0.2.0-beta.1` | Nouvelles fonctions, encore incomplètes | Préversion |
| Candidate | `0.2.0-rc.1` | Plus rien de nouveau, seulement des corrections | Préversion |
| Définitive | `0.2.0` | Testée, recommandée | Latest |

Une nouvelle fonction passe par bêta, puis candidate, puis définitive.
Un correctif passe par candidate, puis définitive.

## Changer de numéro : `scripts/version.ps1`

Ne jamais modifier le numéro à la main. Depuis la racine du dépôt :

| Commande | Effet (exemple) |
| --- | --- |
| `.\scripts\version.ps1 afficher` | Affiche le numéro actuel |
| `.\scripts\version.ps1 fonction` | `0.1.2` devient `0.2.0-beta.1` |
| `.\scripts\version.ps1 correctif` | `0.1.2` devient `0.1.3-rc.1` |
| `.\scripts\version.ps1 beta` | `0.2.0-beta.1` devient `0.2.0-beta.2` |
| `.\scripts\version.ps1 rc` | `0.2.0-beta.2` devient `0.2.0-rc.1` ; `0.2.0-rc.1` devient `0.2.0-rc.2` |
| `.\scripts\version.ps1 finale` | `0.2.0-rc.2` devient `0.2.0` |

Le script refuse ce qui casserait les règles : passer à `0.10`, lancer une nouvelle étape alors
qu'une version n'est pas terminée, revenir en arrière. Il met à jour `Cargo.toml`, `Cargo.lock`
et ajoute la rubrique dans `CHANGELOG.md`, puis affiche les commandes git à lancer.

## Publier

1. Remplir la rubrique de la version dans `CHANGELOG.md`.

2. Commit et `git push origin main`, puis `.\scripts\publier.ps1`. Le script demande la phrase secrète, attend que GitHub ait vérifié le code, pose l'étiquette, attend la publication et signe la version. Arrêté en route, il reprend où il en était. Avec `-SansSigner`, il publie seulement : la version peut être essayée avant d'être proposée. Avec `-Controle`, il n'envoie rien.
3. Le workflow `.github/workflows/publication.yml` compile, fabrique l'installateur et le zip
   portable, calcule les empreintes et crée la version sur GitHub : en préversion si le numéro
   contient `-beta` ou `-rc`, sinon en version définitive.

Fichiers publiés pour la version `X` :

- `yorg-X-windows-x64-setup.exe` : installateur ;
- `yorg-X-windows-x64-portable.zip` : `Yorg.exe`, `visualiseur.exe` et les licences ;
- `SHA256SUMS` : empreintes des deux fichiers ;
- `yorg-X-notes.md` : la rubrique du CHANGELOG.

Une version publiée n'est proposée aux Yorg installés qu'une fois signée : voir [mises-a-jour.md](mises-a-jour.md).
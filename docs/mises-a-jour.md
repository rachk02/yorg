# Mises à jour de Yorg

## Pour l'utilisateur

Paramètres, page « Mises à jour » :

- **Quand une version sort** : installer (réglage de départ), prévenir, ou ne rien faire. Avec le dernier, Yorg ne se connecte pas.
- **Versions** : stables (définitives seulement, réglage de départ) ou bêta (bêta, candidates et définitives). Yorg ne revient jamais à une version plus ancienne.

Un point sur « Paramètres » signale une version prête, ou des nouveautés à lire après une mise à jour. Yorg vérifie une fois par jour au plus. La nouvelle version est téléchargée pendant la lecture, reprend après une coupure, et attend votre accord sur une connexion au forfait. Elle s'installe quand Yorg se ferme, jamais pendant la lecture. « Redémarrer maintenant » installe tout de suite et rouvre les mêmes onglets.

La version portable est seulement prévenue : elle se remplace à la main.

## Ce qui protège l'utilisateur

- Une version n'est proposée que si elle est **signée** (ECDSA P-256). La clé privée n'est ni dans le dépôt ni sur GitHub.
- La signature couvre le numéro, le nom du fichier, sa taille, son empreinte SHA-256 et celle des nouveautés.
- Tout est vérifié après le téléchargement, puis une seconde fois juste avant l'installation.
- Si Yorg reste ouvert ou occupé, l'installation renonce sans rien toucher et recommence à la fermeture suivante, trois fois au plus.
- Seul GitHub est contacté. Aucun document, aucune note, aucun identifiant n'est envoyé.

## Publier une version

1. **Une seule fois** : `.\scripts\cle.ps1` crée la clé. Copier `%USERPROFILE%\.yorg\cle-signature.txt` sur une clé USB rangée ailleurs, puis envoyer `packaging\cle-publique.txt` dans le dépôt.

2. `.\scripts\publier.ps1` publie la version et la signe : les Yorg installés la proposent alors. Une bêta ou une candidate va seulement à ceux qui ont choisi « Bêta ».

3. Pour l'essayer d'abord : `.\scripts\publier.ps1 -SansSigner`. Aucun Yorg ne la propose tant qu'elle n'est pas signée.

4. Après l'essai, relancer `.\scripts\publier.ps1` : il vérifie l'installateur publié, le signe et ajoute `yorg-X-maj.txt` et `yorg-X-maj.sig` à la version. `.\scripts\signer.ps1 X` fait cette seule étape.

Pour arrêter la diffusion d'une version, supprimer son fichier `.sig` sur GitHub. Les Yorg qui l'ont déjà installée la gardent : il faut alors publier un correctif.

Changer de clé : ajouter la nouvelle clé publique à `packaging\cle-publique.txt`, publier une version signée avec l'ancienne, puis signer les suivantes avec la nouvelle.

## Dans le code

| Endroit | Rôle |
| --- | --- |
| `crates/commun/src/maj.rs` | Versions, canaux, avis signé, état partagé, sans réseau |
| `crates/accueil/src/maj.rs` | `Yorg.exe --maj` : recherche, téléchargement, vérification ; installation à la fermeture |
| `crates/lecteur/src/mises_a_jour.rs` | Page des paramètres |
| `packaging/yorg.iss` | Installateur, silencieux pendant une mise à jour |

L'état est dans `%APPDATA%\LecteurPDF\maj`. Le journal de la dernière installation y est aussi : `installation.log`.

Pour les essais, `YORG_ESSAI_ADRESSE` et `YORG_ESSAI_CLE`, lues à la compilation, remplacent GitHub et la clé. Une version publiée ne les utilise jamais.

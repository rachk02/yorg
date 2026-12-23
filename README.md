<p align="center"><img src="assets/logo/yorg-256.png" alt="Logo de Yorg" width="128"></p>

# Yorg

Français | [English](README.en.md)

**Lecteur léger de PDF, EPUB et CBZ pour Windows, écrit en Rust avec GPUI.** Un accueil en grille de couvertures, une bibliothèque dans la barre latérale, un lecteur qui s'ouvre instantanément.

![Licence GPL-3.0](https://img.shields.io/badge/licence-GPL--3.0-blue) ![Windows](https://img.shields.io/badge/plateforme-Windows-0078D6) ![Rust et GPUI](https://img.shields.io/badge/Rust-GPUI-orange) ![Version 0.1.0-rc.1](https://img.shields.io/badge/version-0.1.0--rc.1-lightgrey)

[![Accueil de Yorg : la bibliothèque en grille de couvertures](docs/captures/accueil.png)](docs/captures/accueil.png)

Les livres visibles dans les captures appartiennent à leurs auteurs et éditeurs ; le contrat et la signature sont fictifs.

## Pourquoi Yorg

- **Léger.** L'accueil est un programme Win32 pur (GDI et GDI+) : environ 1 à 6 Mo de mémoire mesurés sur le PC de l'auteur. Le lecteur en attente occupe environ 2 Mo.
- **Instantané.** L'accueil lance le lecteur caché, déjà prêt : l'ouverture d'un PDF n'attend pas le démarrage du lecteur.
- **Une seule fenêtre.** Relancer Yorg ou ouvrir un PDF depuis l'Explorateur ramène la fenêtre existante.
- **Mémoire sous contrôle.** Un plafond de mémoire réglable dans les paramètres.
- **Local.** Les données de l'utilisateur restent sur le disque, dans `%APPDATA%\LecteurPDF`.

## Fonctionnalités

### Bibliothèque

Dossiers suivis dépliables et fichiers ajoutés dans la barre latérale. L'accueil range les documents en grille de couvertures : **En cours**, **À lire**, **Terminés**, avec un panneau de détails et la progression de lecture.

### Onglets

Chaque document s'ouvre dans son onglet ; un document déjà ouvert revient au premier plan. Les onglets se déplacent à la souris et se ferment avec leur croix, un clic du milieu ou Ctrl+W ; le bouton maison pose la bibliothèque par-dessus la lecture, sans les fermer, et la croix de la fenêtre ferme Yorg. Seuls les deux derniers onglets quittés restent prêts en mémoire, sans leurs images : les autres se rouvrent à la page où vous les aviez laissés.

### Lire

Défilement doux, sauts animés, recherche dans le document, zoom, mode lecture, plein écran. Le bouton Affichage propose une page, deux pages, un livre qui se feuillette ou toutes les pages d'un coup d'œil ; le choix, la rotation et la couleur des pages sont retenus pour chaque document. À gauche, un seul panneau réunit la bibliothèque, les miniatures, le plan et les notes. À droite, la tranche du livre montre les chapitres, les rubans et les commentaires, avec un aperçu de la page au survol. Les pages se règlent en couleur : normale, sépia, sombre ou chaude. Le grain, réglable dans « Couleur et grain », s'applique au cadre de la fenêtre et non aux pages.

[![Lecture d'un document dans Yorg, avec un ruban, un passage surligné et un commentaire](docs/captures/lecture.png)](docs/captures/lecture.png)

Les livres EPUB et les bandes dessinées CBZ s'ouvrent comme un PDF : Yorg les met en pages à l'ouverture, en mémoire, sans toucher au fichier. Recherche, plan, notes, comparaison et impression fonctionnent donc de la même façon. Limites actuelles : la taille du texte ne se change qu'avec le zoom, les polices du livre ne sont pas utilisées, l'arabe, l'hébreu et les écritures indiennes sont refusés, ainsi que les livres verrouillés (DRM) et les CBR. Un PDF protégé demande son mot de passe, que Yorg ne garde pas. L'impression (Ctrl+P) montre la feuille telle qu'elle sortira : pages choisies, couleur ou noir et blanc, recto verso, papier, sens, 1, 2 ou 4 pages par feuille. La lecture continue pendant ce temps.

### Annoter

Sélection de texte avec une barre d'actions : copier, copier avec la référence, surligner en 4 couleurs, rechercher, recherche web, traduire. Les commentaires s'écrivent sur place, dans une bande sous le passage, ou se posent n'importe où dans la page ; ils reviennent au survol. Un ruban en haut de la page la marque. Tout est gardé par document, à côté du PDF qui n'est pas modifié, et se copie en Markdown. Un bouton les affiche tous à droite de la page. Pour les partager, « Copie avec les notes » (Ctrl+Maj+S) écrit une copie du PDF que les autres lecteurs affichent avec ses surlignages et ses commentaires. Historique de navigation (Alt+Gauche, Alt+Droite).

### Dessiner et signer

Un stylo, des flèches, des cadres, du texte et votre signature se posent sur la page, se déplacent et se retirent. La signature se trace à la souris ou vient d'une photo, dont le papier est effacé ; elle reste sur le PC. C'est une image de votre signature, pas une signature électronique certifiée.

[![Un contrat fictif avec un cadre, une flèche, un texte et une signature](docs/captures/dessiner.png)](docs/captures/dessiner.png)

### Comparer

Deux documents, ou deux endroits du même, s'affichent côte à côte. Leur défilement peut être lié, avec l'écart de votre choix.

[![Deux livres côte à côte dans Yorg](docs/captures/comparer.png)](docs/captures/comparer.png)

### Remplir et ranger

Un formulaire PDF se remplit dans la page : texte, cases, choix et listes. « Ranger les pages » (Ctrl+Maj+P) les montre toutes : on les glisse, on les tourne, on en retire ou on en extrait, et on y ajoute un autre document. Dans les deux cas, l'original reste intact et le résultat va dans une copie.

[![Rangement des pages : toutes les pages du document en miniatures](docs/captures/ranger.png)](docs/captures/ranger.png)

### Connaître le document

Le panneau d'infos (Ctrl+I) réunit la fiche du livre et la progression. Titre, auteur, éditeur, année, ISBN et langue sont lus dans le PDF, jamais cherchés en ligne ; ce qui est déduit du texte est indiqué comme tel.

[![Panneau d'infos du document : métadonnées et progression](docs/captures/infos.png)](docs/captures/infos.png)

### Régler

Paramètres en huit pages : Général, Apparence, Couleur et grain, Lecture, Mémoire, Raccourcis clavier, Mises à jour, À propos.

[![Page Paramètres de Yorg](docs/captures/parametres.png)](docs/captures/parametres.png)

## Raccourcis clavier

F1 affiche la liste dans l'application.

[![Liste des raccourcis clavier affichée par F1](docs/captures/raccourcis.png)](docs/captures/raccourcis.png)

**Fichiers et fenêtre**

| Touches | Action |
| --- | --- |
| Ctrl+O | Ouvrir des documents (ils rejoignent la bibliothèque) |
| Ctrl+Maj+O | Ajouter un dossier à la bibliothèque |
| Ctrl+W | Fermer l'onglet (le dernier ramène à la bibliothèque) |
| Alt+Origine | Bibliothèque par-dessus la lecture |
| Ctrl+P | Imprimer |
| Ctrl+S | Enregistrer une copie avec notes, dessins et réponses |
| Ctrl+Maj+D | Dessiner sur les pages, signer |
| Ctrl+Maj+K | Comparer deux documents côte à côte |
| Ctrl+Maj+P | Ranger les pages |
| Ctrl+Tab, Ctrl+Maj+Tab | Onglet suivant ou précédent |
| Ctrl+B | Afficher ou masquer la barre latérale |
| F11 | Plein écran |
| Ctrl+Maj+L | Mode lecture (Échap pour sortir) |
| Ctrl+, | Paramètres |
| F1 | Raccourcis clavier |
| Ctrl+Q | Quitter Yorg |

**Navigation**

| Touches | Action |
| --- | --- |
| Droite, Gauche | Page suivante ou précédente |
| Pg.Suiv, Pg.Préc | Page suivante ou précédente |
| Bas, Haut | Défiler |
| Espace, Maj+Espace | Écran suivant ou précédent |
| Début, Fin | Première ou dernière page |
| G | Aller à une page (Entrée pour valider) |
| Alt+Gauche, Alt+Droite | Revenir ou repartir après un saut |
| Maj+Molette | Défiler horizontalement |

**Zoom et affichage**

| Touches | Action |
| --- | --- |
| +, - | Zoom avant ou arrière |
| Ctrl+Molette, Ctrl+0 | Zoom autour du pointeur, zoom 100 % |
| W | Ajuster à la largeur |
| P | Page entière |
| R | Tourner de 90 degrés à droite (Maj+R : à gauche) |
| T | Table des matières |

**Recherche et sélection**

| Touches | Action |
| --- | --- |
| Ctrl+F | Rechercher dans le document |
| Entrée, Maj+Entrée | Résultat suivant ou précédent |
| Ctrl+G, Ctrl+Maj+G | Résultat suivant ou précédent |
| Ctrl+Maj+H | Mode sélection de texte |
| Ctrl+C | Copier la sélection |
| Échap | Effacer la sélection, fermer la recherche |

**Rubans**

| Touches | Action |
| --- | --- |
| Ctrl+D | Poser ou retirer le ruban de la page |

## Mémoire

Mesures faites dans le Gestionnaire des tâches, sur le PC de l'auteur. Elles ne sont pas un banc d'essai général.

| Situation | Mémoire |
| --- | --- |
| Accueil | environ 1 à 6 Mo |
| Lecteur en attente | environ 2 Mo |
| PDF de 150 pages, plafond de 44 Mo | pic de 38,7 Mo |
| PDF de 500 pages, plafond de 44 Mo | pic de 38,4 Mo |

Taille des exécutables : `Yorg.exe` 1 100 288 octets, `visualiseur.exe` 20 841 472 octets.

## Où sont vos fichiers

- Vos documents restent là où ils sont : Yorg ne les copie pas et ne les déplace pas.
- La bibliothèque, les positions de lecture, les rubans et les réglages sont dans `%APPDATA%\LecteurPDF`, avec un dossier par sujet : `surlignages` (surlignages et commentaires), `dessins`, `signatures`, `reponses` (formulaires), `couvertures` et `fiches`.
- Retirer un document de la bibliothèque ne supprime jamais le fichier.

## Confidentialité

Yorg n'a ni compte ni serveur : vos documents et vos notes ne sont jamais envoyés. Deux choses seulement se connectent à Internet. Les mises à jour demandent à GitHub une fois par jour au plus s'il existe une nouvelle version ; un réglage les arrête. Et Rechercher sur le web et Traduire, dans la barre de sélection, ouvrent Google dans votre navigateur, seulement quand vous cliquez dessus.

## Installation

Une première préversion (0.1.0-rc.1) est à télécharger dans les Releases du dépôt, en installateur ou en version portable. Le dossier `packaging` contient le script de l'installateur (Inno Setup), utilisé à chaque publication.

**Numérotation des versions.** Yorg avance doucement : les numéros restent en `0.x.y` et ne dépassent jamais `0.9.x`, avec des étapes bêta, candidate (rc) et définitive. Les règles sont dans [docs/versions.md](docs/versions.md).

## Mises à jour

Yorg installe de lui-même les nouvelles versions stables. Dans les paramètres, vous pouvez préférer être prévenu, tout arrêter, ou suivre les versions bêta. Une mise à jour se télécharge pendant la lecture, est vérifiée avec une signature et s'installe quand vous fermez Yorg. Détails : [docs/mises-a-jour.md](docs/mises-a-jour.md).

## Compiler depuis les sources

Prérequis : Windows et Rust. Le fichier `rust-toolchain.toml` fixe la version de Rust (1.100.1) ; rustup l'installe au premier lancement de `cargo`.

```
cargo build --release
```

Les exécutables sont produits dans `target\release` : `Yorg.exe` (l'accueil) et `visualiseur.exe` (le lecteur). Pour compiler et installer dans `%LOCALAPPDATA%\Yorg` avec un raccourci du menu Démarrer :

```
.\scripts\installer.ps1
```

Un workflow GitHub (`.github/workflows/compilation.yml`) compile Yorg sous Windows à chaque envoi.

## Organisation du dépôt

| Dossier | Contenu |
| --- | --- |
| `crates/accueil` | L'accueil Win32, binaire `Yorg.exe` |
| `crates/lecteur` | Le lecteur GPUI, binaire `visualiseur.exe` |
| `crates/commun` | Code partagé (crate `yorg-commun`) : thème et réglages, bibliothèque, raccourcis |
| `vendor/gpui-pdf` | Copie modifiée de gpui-pdf 0.8.3 (MIT), hors de l'espace de travail |
| `assets` | Logo et icônes |
| `docs/captures` | Captures d'écran de ce README |
| `scripts`, `packaging`, `.github` | Installation, installateur, compilation automatique |

Le détail des versions est dans [CHANGELOG.md](CHANGELOG.md).

## FAQ

**Sur quels systèmes fonctionne Yorg ?** Sur Windows seulement, pour l'instant.

**Pourquoi deux programmes, `Yorg.exe` et `visualiseur.exe` ?** `Yorg.exe` est l'accueil, très léger. Il lance le lecteur (`visualiseur.exe`) caché, pour que l'ouverture d'un PDF soit instantanée.

**Retirer un document de la bibliothèque supprime-t-il mon PDF ?** Non, jamais. Seule l'entrée de la bibliothèque disparaît.

**Yorg envoie-t-il des données quelque part ?** Non. Voir la section Confidentialité.

**Où sont mes surlignages, mes commentaires et mes rubans ?** Dans `%APPDATA%\LecteurPDF`, par document.

**Comment compiler Yorg ?** Voir « Compiler depuis les sources ».

## Ce que Yorg ne fera pas

- Pas de compte ni de synchronisation entre appareils.
- Pas de modification du texte d'un PDF ni de signature électronique certifiée.
- Pas de lecture à voix haute.
- Pas d'autre système que Windows pour l'instant.

## Remerciements

- **hayro**, qui lit et rend les PDF.
- **GPUI**, de Zed Industries, pour l'interface du lecteur.
- **gpui-pdf**, de packetThrower, dont `vendor/gpui-pdf` est une copie modifiée.
- **Hugeicons**, **Quiet** et **Lucide**, pour les icônes.

## Licence

Yorg est publié sous licence **GNU GPL version 3** : voir [LICENSE](LICENSE). Éditeur : Mcarre.

Yorg s'appuie sur d'autres projets, listés dans [THIRD_PARTY.md](THIRD_PARTY.md). En particulier, `vendor/gpui-pdf` est une copie **modifiée** de [gpui-pdf](https://github.com/packetThrower/gpui-pdf), sous licence MIT (voir `vendor/gpui-pdf/LICENSE`), et les icônes viennent de [Hugeicons](https://hugeicons.com) et de [Quiet](https://github.com/s1dashu/quiet-md), sous licence MIT, et de [Lucide](https://lucide.dev), sous licence ISC (voir `assets/icones/LICENCE-lucide.txt`).

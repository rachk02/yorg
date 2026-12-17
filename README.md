<p align="center"><img src="assets/logo/yorg-256.png" alt="Logo de Yorg" width="128"></p>

# Yorg

**Lecteur PDF léger pour Windows, écrit en Rust avec GPUI.** Un accueil en grille de couvertures, une bibliothèque dans la barre latérale, un lecteur qui s'ouvre instantanément.

![Licence GPL-3.0](https://img.shields.io/badge/licence-GPL--3.0-blue) ![Windows](https://img.shields.io/badge/plateforme-Windows-0078D6) ![Rust et GPUI](https://img.shields.io/badge/Rust-GPUI-orange) ![Version 0.1.0-rc.1](https://img.shields.io/badge/version-0.1.0--rc.1-lightgrey)

[![Accueil de Yorg : la bibliothèque en grille de couvertures](docs/captures/accueil.png)](docs/captures/accueil.png)

Les captures de ce dépôt montrent des fichiers de test.

## Pourquoi Yorg

- **Léger.** L'accueil est un programme Win32 pur (GDI et GDI+) : environ 1 à 4 Mo de mémoire mesurés sur le PC de l'auteur. Le lecteur en attente occupe environ 2 Mo.
- **Instantané.** L'accueil lance le lecteur caché, déjà prêt : l'ouverture d'un PDF n'attend pas le démarrage du lecteur.
- **Une seule fenêtre.** Relancer Yorg ou ouvrir un PDF depuis l'Explorateur ramène la fenêtre existante.
- **Mémoire sous contrôle.** Un plafond de mémoire réglable dans les paramètres.
- **Local.** Les données de l'utilisateur restent sur le disque, dans `%APPDATA%\LecteurPDF`.

## Fonctionnalités

### Bibliothèque

Dossiers suivis dépliables et fichiers ajoutés dans la barre latérale. L'accueil range les documents en grille de couvertures : **En cours**, **À lire**, **Terminés**, avec un panneau de détails et la progression de lecture.

### Lire

Défilement doux, sauts animés (retour en haut, signets, pages, historique, recherche), table des matières, recherche dans le document, une page, deux pages ou défilement continu, rotation, zoom, mode lecture, plein écran. Les pages se règlent en couleur : normale, sépia, sombre ou chaude. Le grain, réglable dans « Couleur et grain », s'applique au cadre de la fenêtre et non aux pages.

[![Lecture d'un document dans Yorg, avec un passage surligné](docs/captures/lecture.png)](docs/captures/lecture.png)

### Annoter

Sélection de texte avec une barre d'actions : copier, copier avec la référence, surligner en 4 couleurs, rechercher, recherche web, traduire. Les surlignages sont gardés par document et copiables en Markdown. Signets par page et historique de navigation (Alt+Gauche, Alt+Droite).

### Connaître le document

Le panneau d'infos (Ctrl+I) réunit les métadonnées, la progression, les signets et les surlignages.

[![Panneau d'infos du document : métadonnées, progression, signets et surlignages](docs/captures/infos.png)](docs/captures/infos.png)

### Régler

Paramètres en sept pages : Général, Apparence, Couleur et grain, Lecture, Mémoire, Raccourcis clavier, À propos.

[![Page Paramètres de Yorg](docs/captures/parametres.png)](docs/captures/parametres.png)

## Raccourcis clavier

F1 affiche la liste dans l'application.

[![Liste des raccourcis clavier affichée par F1](docs/captures/raccourcis.png)](docs/captures/raccourcis.png)

**Fichiers et fenêtre**

| Touches | Action |
| --- | --- |
| Ctrl+O | Ouvrir des PDF (ils rejoignent la bibliothèque) |
| Ctrl+Maj+O | Ajouter un dossier à la bibliothèque |
| Ctrl+W | Fermer le document |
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
| Ctrl+0 | Zoom 100 % |
| W | Ajuster à la largeur |
| P | Page entière |
| R | Tourner d'un quart de tour |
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

**Signets**

| Touches | Action |
| --- | --- |
| Ctrl+D | Ajouter ou retirer un signet sur la page |

## Mémoire

Mesures faites dans le Gestionnaire des tâches, sur le PC de l'auteur. Elles ne sont pas un banc d'essai général.

| Situation | Mémoire |
| --- | --- |
| Accueil | environ 1 à 4 Mo |
| Lecteur en attente | environ 2 Mo |
| PDF de 150 pages, plafond de 44 Mo | pic de 38,7 Mo |
| PDF de 500 pages, plafond de 44 Mo | pic de 38,4 Mo |

Taille des exécutables : `Yorg.exe` 768 000 octets, `visualiseur.exe` 17 150 976 octets.

## Où sont vos fichiers

- Vos PDF restent là où ils sont : Yorg ne les copie pas et ne les déplace pas.
- La bibliothèque, les positions de lecture, les signets, les surlignages (dossier `surlignages`), les couvertures (dossier `couvertures`) et les réglages sont dans `%APPDATA%\LecteurPDF`.
- Retirer un document de la bibliothèque ne supprime jamais le fichier.

## Confidentialité

Yorg n'a ni compte ni serveur : aucune donnée n'est envoyée. Rien ne se connecte à Internet, sauf **Rechercher sur le web** et **Traduire** dans la barre de sélection, qui ouvrent Google dans votre navigateur, seulement quand vous cliquez dessus.

## Installation

Aucune version téléchargeable n'est encore publiée : Yorg se compile depuis les sources (voir plus bas). Le dossier `packaging` contient un script d'installateur Inno Setup, pas encore testé.

**Numérotation des versions.** Yorg avance doucement : les numéros restent en `0.x.y` et ne dépassent jamais `0.9.x`, avec des étapes bêta, candidate (rc) et définitive. Les règles sont dans [docs/versions.md](docs/versions.md).

## Compiler depuis les sources

Prérequis : Windows et Rust. Le fichier `rust-toolchain.toml` fixe la version de Rust (1.100.1) ; rustup l'installe au premier lancement de `cargo`.

```
cargo build --release
```

Les exécutables sont produits dans `target\release` : `Yorg.exe` (l'accueil) et `visualiseur.exe` (le lecteur). Pour compiler et installer dans `%LOCALAPPDATA%\Yorg` avec un raccourci du menu Démarrer :

```
.\scripts\installer.ps1
```

Un workflow GitHub (`.github/workflows/compilation.yml`) compile Yorg sous Windows à chaque envoi ; il n'a pas encore été testé.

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

**Où sont mes surlignages et mes signets ?** Dans `%APPDATA%\LecteurPDF`, par document.

**Comment compiler Yorg ?** Voir « Compiler depuis les sources ».

## Ce que Yorg ne fera pas

- Pas de compte ni de synchronisation entre appareils.
- Pas d'édition de PDF ni de signature.
- Pas de lecture à voix haute.
- Pas d'autre système que Windows pour l'instant.

## Remerciements

- **hayro**, qui lit et rend les PDF.
- **GPUI**, de Zed Industries, pour l'interface du lecteur.
- **gpui-pdf**, de packetThrower, dont `vendor/gpui-pdf` est une copie modifiée.
- **Lucide**, pour les icônes.
- **Quiet**, **Arke**, **Sonora** et **Ardia**, dont le style a inspiré celui de Yorg.

## Licence

Yorg est publié sous licence **GNU GPL version 3** : voir [LICENSE](LICENSE). Éditeur : Mcarre.

Yorg s'appuie sur d'autres projets, listés dans [THIRD_PARTY.md](THIRD_PARTY.md). En particulier, `vendor/gpui-pdf` est une copie **modifiée** de [gpui-pdf](https://github.com/packetThrower/gpui-pdf), sous licence MIT (voir `vendor/gpui-pdf/LICENSE`), et les icônes viennent de [Lucide](https://lucide.dev), sous licence ISC (voir `assets/icones/LICENCE-lucide.txt`).

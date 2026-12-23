# Composants tiers

Yorg s'appuie sur ces projets. Leurs licences sont relevées dans leurs fichiers `Cargo.toml`.

| Composant | Rôle dans Yorg | Licence |
|---|---|---|
| [gpui-pdf](https://github.com/packetThrower/gpui-pdf) 0.8.3 | Vue PDF du lecteur. Copie **modifiée** dans `vendor/gpui-pdf` (défilement doux, sélection et surlignages, rotation, une ou deux pages, filtres de couleur, infos du document, couverture). | MIT (voir `vendor/gpui-pdf/LICENSE`) |
| gpui (`gpui-pre` 0.3.16) et `gpui-pre-platform` | Interface du lecteur | Apache-2.0 |
| hayro 0.9 et hayro-syntax | Lecture et rendu des PDF, en Rust | Apache-2.0 OU MIT |
| [lopdf](https://github.com/J-F-Liu/lopdf) 0.47 | Écriture des copies : notes, dessins, réponses, pages rangées | MIT |
| [Hugeicons Free](https://hugeicons.com) 4.5.1 | La plupart des icônes de l'interface (`assets/icones`), trait adapté | MIT (voir `assets/icones/LICENCE-hugeicons.txt`) |
| [Quiet](https://github.com/s1dashu/quiet-md) | Icônes `dossier`, `chevron-d` et `web`, dessinées par le projet Quiet et couvertes par sa licence | MIT (voir `assets/icones/LICENCE-quiet.txt`) |
| [Lucide](https://lucide.dev) | Icônes `clavier` et `sommaire`, flèches de rotation | ISC (voir `assets/icones/LICENCE-lucide.txt`) |
| windows-sys 0.59 | API Windows de l'accueil, et impression | MIT OU Apache-2.0 |
| resvg 0.45 et 0.49 | Conversion des icônes de l'accueil à la compilation ; dessins vectoriels des livres EPUB | Apache-2.0 OU MIT |
| image 0.25 | Images de grain, couvertures, signature et images des livres (PNG, JPEG, GIF, WebP) | MIT OU Apache-2.0 |
| raw-window-handle 0.6 | Accès à la fenêtre Windows depuis GPUI | MIT OU Apache-2.0 OU Zlib |
| embed-resource 3 | Icône intégrée aux exécutables | MIT |

La liste complète des dépendances, avec leurs versions exactes, est dans `Cargo.lock`.
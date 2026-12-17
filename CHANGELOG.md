# Historique des versions

## 0.1.0-rc.1 (première version publique, candidate)

Première version publiée. Numérotation : voir docs/versions.md.

- Une seule fenêtre : relancer Yorg ou ouvrir un PDF depuis l'Explorateur ramène la fenêtre existante.
- Bibliothèque dans la barre latérale, comme Quiet : dossiers suivis dépliables et fichiers ajoutés.
- Accueil en grille de couvertures (En cours, À lire, Terminés) avec un panneau de détails.
- Surlignages en quatre couleurs, gardés par document, et copie en Markdown.
- Panneau d'infos du document (Ctrl+I) : métadonnées, progression, signets, surlignages.
- Sauts animés : retour en haut, signets, pages, historique, recherche.
- Barre latérale accessible en mode lecture.
- Paramètres refaits : Général, Apparence, Couleur et grain, Lecture, Mémoire, Raccourcis clavier, À propos.
- Liste complète des raccourcis (F1).
- Plus de clignotement en fermant un document ou les paramètres.
- Le lecteur en attente n'apparaît plus dans la barre des tâches.
- Code réorganisé en espace de travail : `crates/lecteur`, `crates/accueil`, `crates/commun`.

### Base

- Accueil Win32 et lecteur GPUI, table des matières, recherche, sélection et copie,
  signets, réglages de couleur et de grain, plafond de mémoire.
# Historique des versions

## 0.1.0-rc.4 (candidate)

- Le bouton Paramètres revient dans la barre latérale du lecteur, en bas, quel que soit le panneau ouvert.
- Affichage : la couleur des pages a son titre et chaque choix porte son nom, normale, sépia, sombre ou chaude. Un clic sur « Normale » suffit pour quitter le sépia.

## 0.1.0-rc.3 (candidate)

- Correction : dans les paramètres, un clic pouvait aussi toucher ce qui se trouvait dessous, ouvrir un livre ou fermer la page. Même correction pour l'aide des raccourcis et les barres du mode lecture.
- Correction : la molette fait défiler le panneau ou le menu ouvert, et non le document caché dessous.

## 0.1.0-rc.2 (candidate)

L'essentiel : les livres EPUB et les bandes dessinées CBZ, des onglets, un affichage au choix, des notes dans la marge, l'impression, les formulaires, le dessin et la signature, le rangement des pages et la comparaison de deux documents. Vos données de la version précédente sont gardées.

- EPUB et CBZ : mis en pages à l'ouverture, en mémoire, ils profitent de tout Yorg, avec couverture, plan, fiche, recherche, notes, comparaison, impression et copie en PDF. Les livres verrouillés (DRM), les CBR et les écritures arabe, hébraïque et indiennes sont refusés avec une explication.
- Onglets, comme Quiet : chaque document a le sien, avec déplacement à la souris, clic du milieu, Ctrl+W, Ctrl+Tab et Ctrl+Maj+Tab. Ouvrir plusieurs fichiers ouvre plusieurs onglets.
- Barre du haut refaite : les onglets et les boutons de la fenêtre, puis le dossier, le document et ses outils sur une seconde ligne, qui s'allège quand la fenêtre est étroite.
- Boutons de la fenêtre dans le style de Quiet, avec quatre coins pour agrandir, dans le lecteur et l'accueil. Le bouton de plein écran disparaît ; F11 reste.
- Deux boutons pour tourner le document de 90 degrés, à gauche (Maj+R) ou à droite (R).
- Les paramètres s'ouvrent dans leur propre onglet.
- Correction : après la fermeture d'un document, le lecteur pouvait rester affiché derrière l'accueil, avec une deuxième icône dans la barre des tâches, quand des couvertures manquaient.
- Barre d'outils allégée : chapitre, page, commentaire, recherche et affichage restent visibles ; le reste est rangé dans un menu à trois traits.
- Un seul panneau à gauche : bibliothèque, miniatures des pages, plan et notes.
- Affichage retenu pour chaque document : une page, deux pages, livre ou toutes les pages, défilement continu, taille, papier et rotation.
- Commentaires dans la marge, sur un passage ou n'importe où dans la page. Les surlignages existants sont gardés.
- Les signets deviennent des rubans, posés d'un clic en haut de la page.
- La tranche du livre remplace l'ascenseur : chapitres, rubans, commentaires et aperçu au survol.
- Nouvelles icônes, au même trait partout, et couleur prune du logo à la place du bleu.
- Icônes calées sur les pixels, donc plus nettes, à 100 % comme aux échelles d'affichage supérieures.
- Moins de travail à chaque image : la tranche se dessine en une passe, et une fenêtre immobile ne se redessine plus.
- Fiche de chaque livre : titre, auteur, éditeur, année, ISBN, langue et autres informations lues dans le PDF, affichées dans l'accueil et le panneau d'infos.
- Les livres restés dans Dropbox ou OneDrive sont signalés, avec un bouton pour les télécharger. Au clic, ce bouton devient gris puis se remplit de noir selon l'avancement. Yorg démarre Dropbox ou OneDrive au besoin, et ne télécharge plus rien sans demande.
- Les liens internes et les plans à destinations nommées, fréquents dans les livres, fonctionnent.
- Plan automatique des gros livres sans sommaire préparé sur quatre fils, sans les titres courants répétés.
- Le texte copié ne coupe plus les nombres qui contiennent un 1 (« 2016 » devenait « 20 1 6 »).
- En-tête d'un seul fond, sans bande blanche : l'onglet actif est une pastille claire, avec le titre du chapitre en cours dessous. Les onglets portent des noms lisibles.
- Repère de lecture plus foncé sur la tranche, contrasté dans toutes les couleurs de thème.
- Correction : la bulle d'aide du ruban et des boutons posés sur la page était noire sur noir.
- Défilement bien plus léger : seules les pages proches de l'écran sont posées, et le panneau et la tranche ne se redessinent que s'ils changent. Une image se calcule en 2 ms environ au lieu de 12 sur un livre de 409 pages.
- Correction : la molette sautait d'un cran à l'autre au lieu de glisser, et Ctrl + molette ne zoomait pas.
- Le plan s'ouvre à l'endroit de la lecture et la suit : la ligne en cours est une pastille claire, et les titres qui la contiennent restent bien lisibles.
- Copie avec les notes (Ctrl+Maj+S) : surlignages, commentaires et rubans écrits dans une copie du PDF, visibles dans les autres lecteurs. L'original n'est jamais modifié.
- Commentaires près du texte : ils s'écrivent et se relisent dans une bande sous le passage, au survol, avec un stylo pour les modifier. Un bouton (Ctrl+Maj+M) les affiche tous à droite ; la page rétrécit alors pour rester entière.
- La croix de la fenêtre ferme Yorg. Fermer le dernier onglet laisse la place à la bibliothèque, dans la même fenêtre.
- Bouton maison (Alt+Origine) : la bibliothèque se pose par-dessus la lecture, avec couvertures, recherche et progression. Échap ou un clic à côté ramène au livre, et « Gérer » ouvre l'accueil complet.
- Impression (Ctrl+P) avec la fenêtre de Yorg : aperçu de la feuille telle qu'elle sortira, imprimante, copies, pages, couleur, recto verso, papier, sens, plusieurs pages par feuille et taille. La lecture reste possible pendant ce temps, et un bouton arrête l'impression.
- Mises à jour depuis Yorg : les versions stables s'installent d'elles-mêmes ; un réglage permet d'être seulement prévenu, de tout arrêter ou de suivre les bêta. Un point sur « Paramètres » signale une version prête. Téléchargement pendant la lecture avec reprise après une coupure, signature vérifiée, installation à la fermeture et retour aux mêmes onglets.
- L'installateur propose Yorg dans « Ouvrir avec » et dans les applications par défaut. La désinstallation demande s'il faut garder les notes et les réglages.
- PDF protégés par mot de passe : Yorg le demande à l'ouverture et ne le garde pas. La couverture et la fiche de ces documents ne sont pas enregistrées.
- Ranger les pages (Ctrl+Maj+P) : les glisser, les tourner, en retirer, en extraire, y ajouter un autre PDF. Le résultat va dans un nouveau fichier ; le plan, les notes et les rubans suivent leurs pages, et une page retirée quitte vraiment le fichier.
- Formulaires : les champs se remplissent dans la page (texte, cases, choix, listes), Tab passe au suivant. Les réponses sont gardées par Yorg et s'écrivent dans une copie (Ctrl+S), lisible partout.
- Dessiner sur les pages (Ctrl+Maj+D) : stylo, flèche, cadre, texte et signature, tracée à la souris ou prise en photo. Les dessins sont gardés à côté du PDF, suivent leurs pages, et s'écrivent dans la copie ; ils s'impriment aussi.
- Comparer deux documents côte à côte (Ctrl+Maj+K), avec un défilement lié ou libre et une séparation qui se déplace.
- L'accueil complet s'anime : panneau de détails, couvertures qui se rangent, barre latérale et défilement doux.
- Correction : la page reste entière quand le panneau d'infos s'ouvre, et reprend sa taille quand il se ferme.
- Présentation du projet en anglais (README.en.md).
- Transitions douces : panneaux, onglets, menus, dossiers, survols, mode lecture, zoom et passage d'un document à l'autre. Réglage « Animations » dans Apparence.
- Le zoom garde sous les yeux l'endroit qu'on lisait, au lieu de revenir en haut de la page. Ctrl et la molette zooment autour du pointeur.
- Les flèches et la barre d'espace défilent en douceur, comme la molette.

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
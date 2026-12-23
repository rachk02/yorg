// Liste des raccourcis clavier, commune a l'accueil (coquille) et au lecteur.
// Une touche par segment separe par « + » ; deux combinaisons separees par « / ».

pub const RACCOURCIS: &[(&str, &[(&str, &str)])] = &[
    ("Fichiers et fenêtre", &[
        ("Ctrl+O", "Ouvrir des documents (ils rejoignent la bibliothèque)"),
        ("Ctrl+Maj+O", "Ajouter un dossier à la bibliothèque"),
        ("Alt+Origine", "Bibliothèque par-dessus la lecture"),
        ("Ctrl+Maj+M", "Afficher ou masquer les commentaires à droite"),
        ("Ctrl+P", "Imprimer"),
        ("Ctrl+S", "Enregistrer une copie avec notes, dessins et réponses"),
        ("Ctrl+Maj+K", "Comparer deux documents côte à côte"),
        ("Ctrl+Maj+D", "Dessiner sur les pages, signer"),
        ("Ctrl+Maj+P", "Ranger les pages : déplacer, tourner, retirer, extraire"),
        ("Ctrl+W", "Fermer l'onglet (le dernier ramène à la bibliothèque)"),
        ("Ctrl+Tab / Ctrl+Maj+Tab", "Onglet suivant ou précédent"),
        ("Ctrl+B", "Afficher ou masquer la barre latérale"),
        ("F11", "Plein écran"),
        ("Ctrl+Maj+L", "Mode lecture (Échap pour sortir)"),
        ("Ctrl+,", "Paramètres"),
        ("F1", "Raccourcis clavier"),
        ("Ctrl+Q", "Quitter Yorg"),
    ]),
    ("Navigation", &[
        ("Droite / Gauche", "Page suivante ou précédente"),
        ("Pg.Suiv / Pg.Préc", "Page suivante ou précédente"),
        ("Bas / Haut", "Défiler"),
        ("Espace / Maj+Espace", "Écran suivant ou précédent"),
        ("Début / Fin", "Première ou dernière page"),
        ("G", "Aller à une page (Entrée pour valider)"),
        ("Alt+Gauche / Alt+Droite", "Revenir ou repartir après un saut"),
        ("Maj+Molette", "Défiler horizontalement"),
    ]),
    ("Zoom et affichage", &[
        ("+ / -", "Zoom avant ou arrière"),
        ("Ctrl+Molette", "Zoom autour du pointeur"),
        ("Ctrl+0", "Zoom 100 %"),
        ("W", "Ajuster à la largeur"),
        ("P", "Page entière"),
        ("R / Maj+R", "Tourner de 90° à droite ou à gauche"),
        ("T", "Plan du document"),
    ]),
    ("Recherche et sélection", &[
        ("Ctrl+F", "Rechercher dans le document"),
        ("Entrée / Maj+Entrée", "Résultat suivant ou précédent"),
        ("Ctrl+G / Ctrl+Maj+G", "Résultat suivant ou précédent"),
        ("Ctrl+Maj+H", "Mode sélection de texte"),
        ("Ctrl+C", "Copier la sélection"),
        ("Échap", "Effacer la sélection, fermer la recherche"),
    ]),
    ("Rubans", &[
        ("Ctrl+D", "Poser ou retirer le ruban de la page"),
    ]),
];

/// Decoupe une combinaison en touches : "Ctrl+Maj+O / F1" -> [["Ctrl","Maj","O"],["F1"]].
pub fn touches(combinaison: &str) -> Vec<Vec<&str>> {
    combinaison
        .split(" / ")
        .map(|g| if g == "+" || g == "-" { vec![g] } else { g.split('+').filter(|t| !t.is_empty()).collect() })
        .collect()
}
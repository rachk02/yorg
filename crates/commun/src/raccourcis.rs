// Liste des raccourcis clavier, commune a l'accueil (coquille) et au lecteur.
// Une touche par segment separe par « + » ; deux combinaisons separees par « / ».

pub const RACCOURCIS: &[(&str, &[(&str, &str)])] = &[
    ("Fichiers et fenêtre", &[
        ("Ctrl+O", "Ouvrir des PDF (ils rejoignent la bibliothèque)"),
        ("Ctrl+Maj+O", "Ajouter un dossier à la bibliothèque"),
        ("Ctrl+W", "Fermer le document"),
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
        ("Ctrl+0", "Zoom 100 %"),
        ("W", "Ajuster à la largeur"),
        ("P", "Page entière"),
        ("R", "Tourner d'un quart de tour"),
        ("T", "Table des matières"),
    ]),
    ("Recherche et sélection", &[
        ("Ctrl+F", "Rechercher dans le document"),
        ("Entrée / Maj+Entrée", "Résultat suivant ou précédent"),
        ("Ctrl+G / Ctrl+Maj+G", "Résultat suivant ou précédent"),
        ("Ctrl+Maj+H", "Mode sélection de texte"),
        ("Ctrl+C", "Copier la sélection"),
        ("Échap", "Effacer la sélection, fermer la recherche"),
    ]),
    ("Signets", &[
        ("Ctrl+D", "Ajouter ou retirer un signet sur la page"),
    ]),
];

/// Decoupe une combinaison en touches : "Ctrl+Maj+O / F1" -> [["Ctrl","Maj","O"],["F1"]].
pub fn touches(combinaison: &str) -> Vec<Vec<&str>> {
    combinaison
        .split(" / ")
        .map(|g| if g == "+" || g == "-" { vec![g] } else { g.split('+').filter(|t| !t.is_empty()).collect() })
        .collect()
}
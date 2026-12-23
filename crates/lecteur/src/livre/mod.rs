//! Livres EPUB et bandes dessinees CBZ : transformes en pages PDF, en memoire, a l'ouverture.
//! Tout Yorg s'en sert ensuite comme d'un PDF (recherche, notes, comparaison, impression).

mod cbz;
mod css;
mod epub;
mod html;
mod sortie;
mod zip;

/// Largeur, hauteur, pixels RVBA.
pub type Pixels = (u32, u32, Vec<u8>);

/// Polices : normale, grasse, italique, grasse italique. Un « #2 » designe un rang dans une collection.
pub struct Polices {
    pub serif: [String; 4], pub sans: [String; 4], pub fixe: [String; 4], pub secours: Vec<String>,
    /// Dessine un SVG.
    pub svg: fn(&[u8]) -> Option<Pixels>,
}

/// Pages PDF d'un EPUB ou d'un CBZ.
pub fn convertir(octets: &[u8], polices: &Polices) -> Result<Vec<u8>, String> {
    let z = zip::Archive::ouvrir(octets).ok_or("Ce fichier est abîmé ou n'est pas une archive lisible.")?;
    if z.noms.iter().any(|n| n.eq_ignore_ascii_case("META-INF/container.xml")) { epub::convertir(&z, polices) } else { cbz::convertir(&z) }
}

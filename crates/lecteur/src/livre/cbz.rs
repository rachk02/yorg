//! Bandes dessinees CBZ : les images de l'archive, dans l'ordre, une par page.

use super::{html::{self, Jeton}, sortie::{conclure, preparer, Fiche, Pdf, Prete}, zip::Archive};
use std::sync::atomic::{AtomicUsize, Ordering};

const L: f32 = 595.;

/// « page 2 » avant « page 10 ».
fn cle(t: &str) -> Vec<(String, u64)> {
    let (mut v, mut mot, mut nombre) = (vec![], String::new(), String::new());
    for c in t.to_lowercase().chars().chain(Some('\0')) {
        if c.is_ascii_digit() { nombre.push(c); continue; }
        if !nombre.is_empty() { v.push((std::mem::take(&mut mot), nombre.parse().unwrap_or(u64::MAX))); nombre.clear(); }
        mot.push(c);
    }
    v.push((mot, 0));
    v
}
fn est_image(n: &str) -> bool {
    let court = n.rsplit('/').next().unwrap_or(n);
    !court.starts_with('.') && !n.starts_with("__MACOSX") && court.rsplit_once('.').is_some_and(|(_, e)| ["jpg", "jpeg", "png", "webp", "gif", "jfif"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

pub fn convertir(z: &Archive) -> Result<Vec<u8>, String> {
    let mut noms: Vec<&String> = z.noms.iter().filter(|n| est_image(n)).collect();
    noms.sort_by_cached_key(|n| cle(n));
    if noms.is_empty() { return Err("Cette bande dessinée ne contient aucune image lisible.".into()); }
    // Plusieurs fils : une page en WebP demande d'etre decodee puis reecrite.
    let (suivante, fils) = (AtomicUsize::new(0), std::thread::available_parallelism().map_or(2, |n| n.get()).min(6));
    let mut images: Vec<(usize, Prete)> = std::thread::scope(|s| {
        let travail = || { let mut v = vec![]; loop { let i = suivante.fetch_add(1, Ordering::Relaxed); let Some(n) = noms.get(i) else { return v }; if let Some(p) = z.lire(n).and_then(|o| preparer(&o)) { v.push((i, p)); } } };
        let f: Vec<_> = (0..fils).map(|_| s.spawn(travail)).collect();
        f.into_iter().flat_map(|f| f.join().unwrap_or_default()).collect()
    });
    images.sort_by_key(|i| i.0);
    if images.is_empty() { return Err("Les images de cette bande dessinée n'ont pas pu être lues.".into()); }
    let mut pdf = Pdf::default();
    let arbre = pdf.reserver();
    let mut pages = vec![];
    for (_, p) in images {
        let im = pdf.image(p);
        let h = L * im.h / im.l;
        // Une longue bande verticale est coupee en ecrans, avec la meme image.
        let parts = if h > L * 3. { (h / (L * 1.45)).ceil() as usize } else { 1 };
        let hp = h / parts as f32;
        for k in 0..parts {
            let c = pdf.flux("", format!("q {L} 0 0 {h:.2} 0 {:.2} cm/I Do Q", -h + hp * (k + 1) as f32).as_bytes());
            pages.push(pdf.ajouter(format!("<</Type/Page/Parent {arbre} 0 R/MediaBox[0 0 {L} {hp:.2}]/Resources<</XObject<</I {} 0 R>>>>/Contents {c} 0 R>>", im.objet)));
        }
    }
    Ok(conclure(pdf, arbre, &pages, &[], &fiche(z)))
}

/// ComicInfo.xml : titre, serie, scenariste, editeur.
fn fiche(z: &Archive) -> Fiche {
    let Some(t) = z.noms.iter().find(|n| n.to_lowercase().ends_with("comicinfo.xml")).and_then(|n| z.texte(n)) else { return Fiche::default() };
    let v = html::jetons(&t);
    let champ = |nom: &str| v.windows(2).find_map(|w| match w { [Jeton::Ouvre(n, _, false), Jeton::Texte(t)] if n == nom => Some(t.trim().to_string()), _ => None }).unwrap_or_default();
    let (serie, numero, titre) = (champ("series"), champ("number"), champ("title"));
    let tome = if serie.is_empty() { String::new() } else if numero.is_empty() { serie } else { format!("{serie} {numero}") };
    let titre = match (tome.is_empty(), titre.is_empty()) { (true, _) => titre, (_, true) => tome, _ => format!("{tome} : {titre}") };
    let auteurs = [champ("writer"), champ("penciller")].iter().flat_map(|a| a.split(',').map(|a| a.trim().to_string()).collect::<Vec<_>>()).filter(|a| !a.is_empty()).fold(vec![], |mut v, a| { if !v.contains(&a) { v.push(a); } v });
    Fiche { titre, auteurs, editeur: champ("publisher"), date: champ("year"), langue: champ("languageiso"), ..Default::default() }
}

#[cfg(test)]
mod essais {
    use super::*;
    #[test]
    fn les_pages_se_suivent() {
        let mut v = vec!["c/page 10.jpg", "c/Page 2.jpg", "c/page 1.jpg", "b/3.png", "c/page 02b.jpg"];
        v.sort_by_cached_key(|n| cle(n));
        assert_eq!(v, ["b/3.png", "c/page 1.jpg", "c/Page 2.jpg", "c/page 02b.jpg", "c/page 10.jpg"]);
        assert!(est_image("a/1.JPG") && !est_image("__MACOSX/a/1.jpg") && !est_image("a/._1.jpg") && !est_image("a/texte.txt"));
    }
}

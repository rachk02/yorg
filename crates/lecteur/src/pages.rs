//! Rangement des pages : un nouveau PDF fait des pages d'un ou plusieurs autres, dans l'ordre
//! voulu. Les pages gardent leur contenu tel quel ; celles qu'on retire quittent vraiment le
//! fichier, avec ce qui ne servait qu'a elles.

use crate::copie::suivre;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};
use std::collections::{HashMap, HashSet};

/// Une page du nouveau document : quel fichier, quelle page (depuis 0), quarts de tour ajoutes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Feuille { pub source: usize, pub page: usize, pub tours: u8 }

pub const PROTEGE: &str = "Ce PDF est protégé : ses pages ne peuvent pas être rangées.";
const HERITES: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];

fn decaler(o: &mut Object, d: u32) {
    match o {
        Object::Reference(id) => id.0 += d,
        Object::Array(v) => v.iter_mut().for_each(|o| decaler(o, d)),
        Object::Dictionary(x) => x.iter_mut().for_each(|(_, o)| decaler(o, d)),
        Object::Stream(s) => s.dict.iter_mut().for_each(|(_, o)| decaler(o, d)),
        _ => {}
    }
}

/// Valeur d'une page ou heritee, telle qu'elle est ecrite (une reference reste une reference).
fn heritee(doc: &Document, page: ObjectId, cle: &[u8]) -> Option<Object> {
    let mut d = doc.get_dictionary(page).ok()?;
    for _ in 0..64 {
        if let Ok(v) = d.get(cle) { return Some(v.clone()); }
        d = suivre(doc, d.get(b"Parent").ok()?)?.as_dict().ok()?;
    }
    None
}

/// Destinations nommees : le nom, et la page qu'il designe.
fn noms(doc: &Document) -> HashMap<Vec<u8>, ObjectId> {
    fn arbre(doc: &Document, o: &Object, n: usize, t: &mut HashMap<Vec<u8>, ObjectId>) {
        let Some(d) = suivre(doc, o).and_then(|o| o.as_dict().ok()) else { return };
        if n > 32 { return; }
        if let Some(v) = d.get(b"Names").ok().and_then(|o| suivre(doc, o)?.as_array().ok()) {
            for c in v.as_chunks::<2>().0 {
                if let (Some(k), Some(p)) = (suivre(doc, &c[0]).and_then(|o| o.as_str().ok()), page_de(doc, &c[1], &HashMap::new())) { t.insert(k.to_vec(), p); }
            }
        }
        if let Some(v) = d.get(b"Kids").ok().and_then(|o| suivre(doc, o)?.as_array().ok()) { for k in v { arbre(doc, k, n + 1, t); } }
    }
    let mut t = HashMap::new();
    let Ok(racine) = doc.catalog() else { return t };
    if let Some(d) = racine.get(b"Names").ok().and_then(|o| suivre(doc, o)?.as_dict().ok()?.get(b"Dests").ok()) { arbre(doc, d, 0, &mut t); }
    if let Some(d) = racine.get(b"Dests").ok().and_then(|o| suivre(doc, o)?.as_dict().ok()) {
        for (k, o) in d.iter() { if let Some(p) = page_de(doc, o, &HashMap::new()) { t.insert(k.clone(), p); } }
    }
    t
}
fn page_de(doc: &Document, dest: &Object, noms: &HashMap<Vec<u8>, ObjectId>) -> Option<ObjectId> {
    match suivre(doc, dest)? {
        Object::Array(v) => v.first()?.as_reference().ok(),
        Object::Dictionary(d) => page_de(doc, d.get(b"D").ok()?, noms),
        Object::String(s, _) | Object::Name(s) => noms.get(s).copied(),
        _ => None,
    }
}

/// Garde les lignes du plan qui menent a une page presente (ou qui en contiennent une) et les
/// rattache entre elles. Renvoie celles de ce niveau, et le nombre de lignes visibles.
fn trier_plan(doc: &mut Document, parent: ObjectId, noms: &HashMap<Vec<u8>, ObjectId>, vues: &mut HashSet<ObjectId>, n: usize) -> i64 {
    let mut gardees: Vec<ObjectId> = Vec::new();
    let mut visibles = 0;
    let mut suivant = doc.get_dictionary(parent).ok().and_then(|d| d.get(b"First").ok()?.as_reference().ok());
    while let Some(id) = suivant.filter(|id| n < 64 && vues.insert(*id)) {
        let Ok(d) = doc.get_dictionary(id).cloned() else { break };
        suivant = d.get(b"Next").ok().and_then(|o| o.as_reference().ok());
        let dest = d.get(b"Dest").ok().or_else(|| suivre(doc, d.get(b"A").ok()?)?.as_dict().ok()?.get(b"D").ok());
        let vivante = match dest { Some(o) => page_de(doc, o, noms).is_some_and(|p| doc.objects.contains_key(&p)), None => d.has(b"A") || !d.has(b"First") };
        let sous = trier_plan(doc, id, noms, vues, n + 1);
        if !vivante && doc.get_dictionary(id).is_ok_and(|d| !d.has(b"First")) { continue; }
        // Un nombre negatif veut dire « replie » : la ligne garde son etat.
        let ouvert = d.get(b"Count").and_then(Object::as_i64).unwrap_or(0) > 0;
        if let Ok(d) = doc.get_dictionary_mut(id) {
            // Un chapitre dont la page est partie garde son titre au-dessus des autres.
            if !vivante { d.remove(b"Dest"); d.remove(b"A"); }
            if sous > 0 { d.set("Count", if ouvert { sous } else { -sous }); } else { d.remove(b"Count"); }
        }
        visibles += 1 + if ouvert { sous } else { 0 };
        gardees.push(id);
    }
    for (k, id) in gardees.iter().enumerate() {
        let Ok(d) = doc.get_dictionary_mut(*id) else { continue };
        d.set("Parent", parent);
        match k.checked_sub(1) { Some(p) => d.set("Prev", gardees[p]), None => { d.remove(b"Prev"); } }
        match gardees.get(k + 1) { Some(s) => d.set("Next", *s), None => { d.remove(b"Next"); } }
    }
    if let Ok(d) = doc.get_dictionary_mut(parent) {
        match (gardees.first(), gardees.last()) {
            (Some(a), Some(b)) => { d.set("First", *a); d.set("Last", *b); }
            _ => { d.remove(b"First"); d.remove(b"Last"); d.remove(b"Count"); }
        }
    }
    visibles
}

pub fn composer(sources: &[&[u8]], plan: &[Feuille]) -> Result<Vec<u8>, String> {
    if plan.is_empty() { return Err("Il faut garder au moins une page.".into()); }
    let lire = |o: &[u8]| -> Result<Document, String> {
        let doc = Document::load_mem(o).map_err(|e| if o.windows(8).any(|w| w == b"/Encrypt") { PROTEGE.to_string() } else { format!("Ce PDF n'a pas pu être relu ({e}).") })?;
        if doc.is_encrypted() || doc.was_encrypted() || doc.trailer.has(b"Encrypt") { return Err(PROTEGE.into()); }
        Ok(doc)
    };
    // Tous les fichiers dans un seul : les numeros des suivants sont decales apres les premiers.
    let mut doc = lire(sources.first().ok_or("Aucun document.")?)?;
    let mut ids: Vec<Vec<ObjectId>> = vec![doc.page_iter().collect()];
    for s in &sources[1..] {
        let autre = lire(s)?;
        let max = |d: &Document| d.max_id.max(d.objects.keys().map(|k| k.0).max().unwrap_or(0));
        let d = max(&doc);
        ids.push(autre.page_iter().map(|p| (p.0 + d, p.1)).collect());
        doc.max_id = d + max(&autre);
        if autre.version > doc.version { doc.version = autre.version.clone(); }
        for (id, mut o) in autre.objects { decaler(&mut o, d); doc.objects.insert((id.0 + d, id.1), o); }
    }
    let illisible = |e: lopdf::Error| format!("Ce PDF n'a pas pu être rangé ({e}).");
    let racine = doc.trailer.get(b"Root").and_then(Object::as_reference).map_err(illisible)?;
    let arbre = doc.new_object_id();
    let noms = noms(&doc);

    let mut posees: HashSet<ObjectId> = HashSet::new();
    let mut enfants: Vec<Object> = Vec::with_capacity(plan.len());
    let mut neuves: Vec<(ObjectId, Dictionary)> = Vec::with_capacity(plan.len());
    for f in plan {
        let id = *ids.get(f.source).and_then(|v| v.get(f.page)).ok_or("Une page n'a pas été retrouvée.")?;
        let mut d = doc.get_dictionary(id).map_err(illisible)?.clone();
        for cle in HERITES { if let Some(v) = heritee(&doc, id, cle) { d.set(cle, v); } }
        let avant = d.get(b"Rotate").ok().and_then(|o| suivre(&doc, o)?.as_float().ok()).unwrap_or(0.) as i64;
        if f.tours % 4 != 0 || d.has(b"Rotate") { d.set("Rotate", (avant + 90 * f.tours as i64).rem_euclid(360)); }
        d.set("Parent", arbre);
        // La meme page deux fois : la seconde est une page a part entiere.
        let id = if posees.insert(id) { id } else { let n = doc.new_object_id(); posees.insert(n); n };
        enfants.push(id.into());
        neuves.push((id, d));
    }

    // Pages retirees, et annotations qui n'etaient que sur elles.
    let annots = |d: &Dictionary, doc: &Document| -> Vec<ObjectId> {
        d.get(b"Annots").ok().and_then(|o| suivre(doc, o)?.as_array().ok()).map(|v| v.iter().filter_map(|o| o.as_reference().ok()).collect()).unwrap_or_default()
    };
    let retirees: Vec<ObjectId> = ids.iter().flatten().filter(|p| !posees.contains(p)).copied().collect();
    let gardees: HashSet<ObjectId> = neuves.iter().flat_map(|(_, d)| annots(d, &doc)).collect();
    let parties: Vec<ObjectId> = retirees.iter().filter_map(|p| Some(annots(doc.get_dictionary(*p).ok()?, &doc))).flatten().filter(|a| !gardees.contains(a)).collect();
    for id in retirees.iter().chain(&parties) { doc.objects.remove(id); }
    for (id, d) in neuves { doc.objects.insert(id, d.into()); }
    doc.objects.insert(arbre, dictionary! { "Type" => "Pages", "Count" => enfants.len() as i64, "Kids" => enfants }.into());

    let ordre_change = plan.len() != ids[0].len() || plan.iter().enumerate().any(|(i, f)| f.source != 0 || f.page != i);
    if !retirees.is_empty() {
        // Champs de formulaire et arbres de noms : plus de renvoi vers ce qui est parti.
        let presents: HashSet<ObjectId> = doc.objects.keys().copied().collect();
        for o in doc.objects.values_mut() {
            let Ok(d) = o.as_dict_mut() else { continue };
            for cle in [&b"Kids"[..], b"Fields"] {
                if let Ok(Object::Array(v)) = d.get_mut(cle) { v.retain(|o| o.as_reference().map_or(true, |id| presents.contains(&id))); }
            }
        }
        // Un champ dont tous les carres sont partis part aussi, avec sa reponse.
        loop {
            let vides: HashSet<ObjectId> = doc.objects.iter().filter(|(_, o)| o.as_dict().is_ok_and(|d| (d.has(b"T") || d.has(b"FT")) && !d.has(b"Subtype") && d.get(b"Kids").and_then(Object::as_array).is_ok_and(|v| v.is_empty()))).map(|(id, _)| *id).collect();
            if vides.is_empty() { break; }
            for id in &vides { doc.objects.remove(id); }
            for o in doc.objects.values_mut() {
                let Ok(d) = o.as_dict_mut() else { continue };
                for cle in [&b"Kids"[..], b"Fields"] {
                    if let Ok(Object::Array(v)) = d.get_mut(cle) { v.retain(|o| o.as_reference().map_or(true, |id| !vides.contains(&id))); }
                }
            }
        }
        let plan_id = doc.get_dictionary(racine).ok().and_then(|d| d.get(b"Outlines").ok()?.as_reference().ok());
        if let Some(p) = plan_id {
            let n = trier_plan(&mut doc, p, &noms, &mut HashSet::new(), 0);
            if let Ok(d) = doc.get_dictionary_mut(p) { if n > 0 { d.set("Count", n); } }
            if n == 0 { if let Ok(d) = doc.get_dictionary_mut(racine) { d.remove(b"Outlines"); d.remove(b"PageMode"); } }
        }
    }
    let ouverture_morte = doc.get_dictionary(racine).ok().and_then(|d| page_de(&doc, d.get(b"OpenAction").ok()?, &noms)).is_some_and(|p| !doc.objects.contains_key(&p));
    let d = doc.get_dictionary_mut(racine).map_err(illisible)?;
    d.set("Pages", arbre);
    if ordre_change { d.remove(b"PageLabels"); }
    if ouverture_morte { d.remove(b"OpenAction"); }
    // La structure de lecture decrit aussi les pages parties, avec leur texte.
    if !retirees.is_empty() { for cle in [&b"StructTreeRoot"[..], b"MarkInfo", b"Threads", b"Perms"] { d.remove(cle); } }
    doc.prune_objects();
    let mut sortie = Vec::new();
    doc.save_to(&mut sortie).map_err(|e| format!("Le nouveau PDF n'a pas pu être écrit ({e})."))?;
    Ok(sortie)
}

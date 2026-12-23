//! Ecriture du PDF en memoire : pages, images, polices reduites aux signes utilises, liens et plan.

use std::{collections::{BTreeMap, HashMap}, io::Write};

pub fn serrer(o: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let _ = e.write_all(o);
    e.finish().unwrap_or_default()
}
/// Texte d'un dictionnaire PDF, en UTF-16.
pub fn chaine(t: &str) -> String { "<FEFF".to_string() + &t.encode_utf16().map(|u| format!("{u:04X}")).collect::<String>() + ">" }

#[derive(Default)]
pub struct Pdf { objets: Vec<Vec<u8>> }
impl Pdf {
    pub fn reserver(&mut self) -> usize { self.objets.push(Vec::new()); self.objets.len() }
    pub fn poser(&mut self, n: usize, t: impl Into<Vec<u8>>) { self.objets[n - 1] = t.into(); }
    pub fn ajouter(&mut self, t: impl Into<Vec<u8>>) -> usize { self.objets.push(t.into()); self.objets.len() }
    pub fn flux(&mut self, dico: &str, donnees: &[u8]) -> usize {
        let mut v = format!("<<{dico}/Length {}>>stream\n", donnees.len()).into_bytes();
        v.extend_from_slice(donnees);
        v.extend_from_slice(b"\nendstream");
        self.ajouter(v)
    }
    pub fn finir(self, racine: usize, infos: usize) -> Vec<u8> {
        let mut s = Vec::with_capacity(self.objets.iter().map(|o| o.len() + 40).sum::<usize>() + 1000);
        s.extend_from_slice(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n");
        let mut places = Vec::with_capacity(self.objets.len());
        for (i, o) in self.objets.into_iter().enumerate() {
            places.push(s.len());
            let _ = writeln!(s, "{} 0 obj", i + 1);
            s.extend_from_slice(if o.is_empty() { b"null" } else { &o });
            s.extend_from_slice(b"\nendobj\n");
        }
        let x = s.len();
        let _ = write!(s, "xref\n0 {}\n0000000000 65535 f \n", places.len() + 1);
        for p in &places { let _ = writeln!(s, "{p:010} 00000 n "); }
        let _ = write!(s, "trailer\n<</Size {}/Root {racine} 0 R/Info {infos} 0 R>>\nstartxref\n{x}\n%%EOF\n", places.len() + 1);
        s
    }
}

// ---------- Images ----------

#[derive(Clone, Copy, Debug)]
pub struct Image { pub objet: usize, pub l: f32, pub h: f32 }

fn n16(o: &[u8], i: usize) -> Option<u32> { Some(u16::from_be_bytes(o.get(i..i + 2)?.try_into().ok()?) as u32) }
fn n32(o: &[u8], i: usize) -> Option<u32> { Some(u32::from_be_bytes(o.get(i..i + 4)?.try_into().ok()?)) }

/// Largeur, hauteur et composantes d'un JPEG ; vrai si Adobe a inverse ses couleurs.
fn jpeg(o: &[u8]) -> Option<(u32, u32, u8, bool)> {
    let (mut i, mut adobe) = (2, false);
    loop {
        while *o.get(i)? != 0xff { i += 1; }
        while *o.get(i)? == 0xff { i += 1; }
        let m = o[i];
        i += 1;
        if matches!(m, 0x01 | 0xd0..=0xd8) { continue; }
        if m == 0xee && o.get(i + 2..i + 7) == Some(b"Adobe") { adobe = true; }
        if matches!(m, 0xc0..=0xc2) { return if *o.get(i + 2)? == 8 { Some((n16(o, i + 5)?, n16(o, i + 3)?, *o.get(i + 7)?, adobe)) } else { None }; }
        // Codages rares : le moteur ne les lit pas.
        if matches!(m, 0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf | 0xd9 | 0xda) { return None; }
        i += n16(o, i)? as usize;
    }
}

/// Donnees d'une image, pretes pour le PDF : dictionnaire et flux. Peut servir dans plusieurs fils.
pub struct Prete { dico: String, flux: Vec<u8>, l: u32, h: u32 }

/// PNG simple : ses donnees compressees passent telles quelles.
fn png(o: &[u8]) -> Option<Prete> {
    if !o.starts_with(b"\x89PNG\r\n\x1a\n") { return None; }
    let (l, h, bits, genre, entrelace) = (n32(o, 16)?, n32(o, 20)?, *o.get(24)?, *o.get(25)?, *o.get(28)?);
    if entrelace != 0 || bits > 8 || !matches!(genre, 0 | 2 | 3) { return None; }
    let (mut i, mut flux, mut palette) = (8, Vec::new(), Vec::new());
    loop {
        let n = n32(o, i)? as usize;
        let d = o.get(i + 8..i.checked_add(8)?.checked_add(n)?)?;
        match &o[i + 4..i + 8] { b"IDAT" => flux.extend_from_slice(d), b"PLTE" => palette = d.to_vec(), b"tRNS" => return None, b"IEND" => break, _ => {} }
        i += n + 12;
    }
    let (couleurs, k) = match genre {
        0 => ("/DeviceGray".to_string(), 1),
        2 => ("/DeviceRGB".to_string(), 3),
        _ => (format!("[/Indexed/DeviceRGB {}<{}>]", (palette.len() / 3).checked_sub(1)?, palette.iter().map(|c| format!("{c:02x}")).collect::<String>()), 1),
    };
    Some(Prete { dico: format!("/ColorSpace{couleurs}/BitsPerComponent {bits}/Filter/FlateDecode/DecodeParms<</Predictor 15/Colors {k}/BitsPerComponent {bits}/Columns {l}>>"), flux, l, h })
}

pub fn preparer(o: &[u8]) -> Option<Prete> {
    if o.starts_with(&[0xff, 0xd8]) {
        if let Some((l, h, n, adobe)) = jpeg(o).filter(|j| j.0 > 0 && j.1 > 0) {
            let c = match n { 1 => "/DeviceGray", 3 => "/DeviceRGB", 4 => "/DeviceCMYK", _ => return None };
            let inverse = if n == 4 && adobe { "/Decode[1 0 1 0 1 0 1 0]" } else { "" };
            return Some(Prete { dico: format!("/ColorSpace{c}/BitsPerComponent 8/Filter/DCTDecode{inverse}"), flux: o.to_vec(), l, h });
        }
    }
    if let Some(p) = png(o) { return Some(p); }
    let mut limites = image::Limits::default();
    limites.max_alloc = Some(512 << 20);
    let mut lecteur = image::ImageReader::new(std::io::Cursor::new(o)).with_guessed_format().ok()?;
    lecteur.limits(limites);
    let im = lecteur.decode().ok()?.into_rgba8();
    Some(depuis_rgba(im.width(), im.height(), im.as_raw()))
}
/// Image en couleurs et transparence, posee sur du blanc.
pub fn depuis_rgba(l: u32, h: u32, px: &[u8]) -> Prete {
    let rgb: Vec<u8> = px.as_chunks::<4>().0.iter().flat_map(|p| { let a = p[3] as u32; [0, 1, 2].map(|i| ((p[i] as u32 * a + 255 * (255 - a)) / 255) as u8) }).collect();
    // Un grand scan pese beaucoup moins en JPEG ; un petit dessin garde ses pixels exacts.
    if l as usize * h as usize > 300_000 {
        let mut v = Vec::new();
        if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut v, 92).encode(&rgb, l, h, image::ExtendedColorType::Rgb8).is_ok() {
            return Prete { dico: "/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/DCTDecode".into(), flux: v, l, h };
        }
    }
    Prete { dico: "/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/FlateDecode".into(), flux: serrer(&rgb), l, h }
}
impl Pdf {
    pub fn image(&mut self, p: Prete) -> Image {
        let objet = self.flux(&format!("/Type/XObject/Subtype/Image/Width {}/Height {}{}", p.l, p.h, p.dico), &p.flux);
        Image { objet, l: p.l as f32, h: p.h as f32 }
    }
}

// ---------- Polices ----------

pub struct Police { octets: Vec<u8>, rang: u32, unites: f32, signes: HashMap<char, Option<(u16, f32)>>, servis: BTreeMap<u16, char> }
impl Police {
    pub fn lire(f: &str) -> Option<Self> {
        // « fichier.ttc#2 » : troisieme police d'une collection.
        let (f, rang) = f.split_once('#').map_or((f, 0), |(f, r)| (f, r.parse().unwrap_or(0)));
        let octets = std::fs::read(f).ok()?;
        let p = ttf_parser::Face::parse(&octets, rang).ok()?;
        p.tables().glyf?;
        let unites = p.units_per_em() as f32;
        Some(Self { octets, rang, unites, signes: HashMap::new(), servis: BTreeMap::new() })
    }
    /// Signes et largeurs (pour un corps de 1) d'un texte ; rien si un signe manque.
    pub fn mesurer(&mut self, t: &str) -> Option<Vec<(u16, f32)>> {
        if t.chars().any(|c| !self.signes.contains_key(&c)) {
            let p = ttf_parser::Face::parse(&self.octets, self.rang).ok()?;
            for c in t.chars() { self.signes.entry(c).or_insert_with(|| p.glyph_index(c).map(|g| (g.0, p.glyph_hor_advance(g).unwrap_or(0) as f32 / p.units_per_em() as f32))); }
        }
        t.chars().map(|c| self.signes[&c]).collect()
    }
    /// Largeur de la case vide, pour un corps de 1.
    pub fn case(&self) -> f32 { ttf_parser::Face::parse(&self.octets, self.rang).ok().and_then(|p| p.glyph_hor_advance(ttf_parser::GlyphId(0))).unwrap_or(0) as f32 / self.unites }
    pub fn servir(&mut self, g: u16, c: char) { self.servis.entry(g).or_insert(c); }
    pub fn sert(&self) -> bool { !self.servis.is_empty() }

    /// Police TrueType reduite : les numeros restent, seuls les dessins utilises sont gardes.
    fn reduite(&self) -> Option<Vec<u8>> {
        let o = &self.octets;
        let base = if o.starts_with(b"ttcf") { n32(o, 12 + 4 * self.rang as usize)? as usize } else { 0 };
        let mut tables = BTreeMap::new();
        for i in 0..n16(o, base + 4)? as usize { let e = base + 12 + 16 * i; tables.insert(o.get(e..e + 4)?, (n32(o, e + 8)? as usize, n32(o, e + 12)? as usize)); }
        let prendre = |t: &[u8; 4]| tables.get(&t[..]).and_then(|&(d, n)| o.get(d..d + n));
        let (tete, loca, glyf) = (prendre(b"head")?, prendre(b"loca")?, prendre(b"glyf")?);
        let long = n16(tete, 50)? == 1;
        let n = n16(prendre(b"maxp")?, 4)? as usize;
        let place = |g: usize| if long { n32(loca, 4 * g).map(|v| v as usize) } else { n16(loca, 2 * g).map(|v| 2 * v as usize) };
        let mut garder = std::collections::BTreeSet::from([0usize]);
        let mut pile: Vec<usize> = self.servis.keys().map(|&g| g as usize).collect();
        while let Some(g) = pile.pop() {
            if g >= n || !garder.insert(g) { continue; }
            // Un accent compose a besoin de ses morceaux.
            let d = glyf.get(place(g)?..place(g + 1)?)?;
            if d.len() > 10 && d[0] & 0x80 != 0 {
                let mut i = 10;
                loop {
                    let f = n16(d, i)?;
                    pile.push(n16(d, i + 2)? as usize);
                    i += 4 + if f & 1 != 0 { 4 } else { 2 } + if f & 8 != 0 { 2 } else if f & 0x40 != 0 { 4 } else if f & 0x80 != 0 { 8 } else { 0 };
                    if f & 0x20 == 0 { break; }
                }
            }
        }
        let (mut dessins, mut places) = (Vec::new(), Vec::with_capacity(4 * n + 4));
        for g in 0..n {
            places.extend_from_slice(&(dessins.len() as u32).to_be_bytes());
            if garder.contains(&g) { dessins.extend_from_slice(glyf.get(place(g)?..place(g + 1)?)?); while dessins.len() % 4 != 0 { dessins.push(0); } }
        }
        places.extend_from_slice(&(dessins.len() as u32).to_be_bytes());
        let mut tete = tete.to_vec();
        tete[50..52].copy_from_slice(&[0, 1]);
        let mut v: Vec<(&[u8; 4], Vec<u8>)> = vec![];
        for t in [b"cvt ", b"fpgm"] { if let Some(d) = prendre(t) { v.push((t, d.to_vec())); } }
        v.push((b"glyf", dessins));
        v.push((b"head", tete));
        for t in [b"hhea", b"hmtx"] { v.push((t, prendre(t)?.to_vec())); }
        v.push((b"loca", places));
        v.push((b"maxp", prendre(b"maxp")?.to_vec()));
        if let Some(d) = prendre(b"prep") { v.push((b"prep", d.to_vec())); }
        let k = v.len() as u16;
        let e = 15 - k.leading_zeros() as u16;
        let mut s = vec![0, 1, 0, 0];
        for x in [k, 16 << e, e, 16 * k - (16 << e)] { s.extend_from_slice(&x.to_be_bytes()); }
        let mut d = 12 + 16 * v.len();
        for (nom, t) in &v {
            s.extend_from_slice(&nom[..]);
            let somme = t.chunks(4).fold(0u32, |a, c| { let mut q = [0; 4]; q[..c.len()].copy_from_slice(c); a.wrapping_add(u32::from_be_bytes(q)) });
            for x in [somme, d as u32, t.len() as u32] { s.extend_from_slice(&x.to_be_bytes()); }
            d += t.len().div_ceil(4) * 4;
        }
        for (_, t) in v { s.extend_from_slice(&t); while s.len() % 4 != 0 { s.push(0); } }
        Some(s)
    }
    pub fn ecrire(&self, pdf: &mut Pdf, nom: &str) -> Option<usize> {
        let p = ttf_parser::Face::parse(&self.octets, self.rang).ok()?;
        let f = self.reduite()?;
        let fichier = pdf.flux(&format!("/Filter/FlateDecode/Length1 {}", f.len()), &serrer(&f));
        let m = |v: i16| (v as f32 * 1000. / self.unites).round();
        let b = p.global_bounding_box();
        let nom = format!("YORGAA+{nom}");
        let desc = pdf.ajouter(format!("<</Type/FontDescriptor/FontName/{nom}/Flags 4/FontBBox[{} {} {} {}]/ItalicAngle {}/Ascent {}/Descent {}/CapHeight {}/StemV 80/FontFile2 {fichier} 0 R>>",
            m(b.x_min), m(b.y_min), m(b.x_max), m(b.y_max), if p.is_italic() { -12 } else { 0 }, m(p.ascender()), m(p.descender()), m(p.capital_height().unwrap_or(p.ascender()))));
        let largeurs: String = self.servis.keys().map(|&g| format!("{g}[{}]", m(p.glyph_hor_advance(ttf_parser::GlyphId(g)).unwrap_or(0) as i16))).collect();
        let cid = pdf.ajouter(format!("<</Type/Font/Subtype/CIDFontType2/BaseFont/{nom}/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>/FontDescriptor {desc} 0 R/W[{largeurs}]/CIDToGIDMap/Identity>>"));
        let mut t = String::from("/CIDInit/ProcSet findresource begin 12 dict begin begincmap/CMapName/Yorg def/CMapType 2 def 1 begincodespacerange<0000><FFFF>endcodespacerange\n");
        let l: Vec<_> = self.servis.iter().collect();
        for c in l.chunks(100) {
            t += &format!("{} beginbfchar\n", c.len());
            for (g, c) in c { let mut u = [0; 2]; t += &format!("<{g:04X}><{}>\n", c.encode_utf16(&mut u).iter().map(|x| format!("{x:04X}")).collect::<String>()); }
            t += "endbfchar\n";
        }
        t += "endcmap end end";
        let uni = pdf.flux("/Filter/FlateDecode", &serrer(t.as_bytes()));
        Some(pdf.ajouter(format!("<</Type/Font/Subtype/Type0/BaseFont/{nom}/Encoding/Identity-H/DescendantFonts[{cid} 0 R]/ToUnicode {uni} 0 R>>")))
    }
}

// ---------- Document ----------

/// Un titre du plan : niveau, texte, page (a partir de zero) et hauteur depuis le bas.
pub struct Titre { pub niveau: usize, pub texte: String, pub page: usize, pub y: f32 }

#[derive(Default, Clone, Debug)]
pub struct Fiche { pub titre: String, pub auteurs: Vec<String>, pub editeur: String, pub date: String, pub langue: String, pub isbn: String, pub sujet: String }

fn xml(t: &str) -> String { t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;") }

/// Pages deja decrites (`pages` : numeros d'objets) : plan, fiche du livre et fin du fichier.
pub fn conclure(mut pdf: Pdf, arbre: usize, pages: &[usize], titres: &[Titre], f: &Fiche) -> Vec<u8> {
    pdf.poser(arbre, format!("<</Type/Pages/Count {}/Kids[{}]>>", pages.len(), pages.iter().map(|p| format!("{p} 0 R ")).collect::<String>()));
    let mut plan = String::new();
    if !titres.is_empty() {
        let racine = pdf.reserver();
        let objets: Vec<usize> = titres.iter().map(|_| pdf.reserver()).collect();
        // Parent, precedent et suivant de chacun, d'apres les niveaux.
        let (mut parent, mut pile) = (vec![None; titres.len()], Vec::<usize>::new());
        for i in 0..titres.len() {
            while pile.last().is_some_and(|&p| titres[p].niveau >= titres[i].niveau) { pile.pop(); }
            parent[i] = pile.last().copied();
            pile.push(i);
        }
        let mut enfants: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
        for (i, p) in parent.iter().enumerate() { enfants.entry(*p).or_default().push(i); }
        let r = |i: usize| format!("{} 0 R", objets[i]);
        for (p, v) in &enfants {
            for (k, &i) in v.iter().enumerate() {
                let t = &titres[i];
                let mut d = format!("<</Title{}/Parent {}/Dest[{} 0 R/XYZ 0 {:.1} 0]", chaine(&t.texte), p.map_or(format!("{racine} 0 R"), r), pages[t.page.min(pages.len() - 1)], t.y);
                if k > 0 { d += &format!("/Prev {}", r(v[k - 1])); }
                if k + 1 < v.len() { d += &format!("/Next {}", r(v[k + 1])); }
                if let Some(e) = enfants.get(&Some(i)) { d += &format!("/First {}/Last {}/Count -{}", r(e[0]), r(e[e.len() - 1]), e.len()); }
                pdf.poser(objets[i], d + ">>");
            }
        }
        let v = &enfants[&None];
        pdf.poser(racine, format!("<</Type/Outlines/First {}/Last {}/Count {}>>", r(v[0]), r(v[v.len() - 1]), v.len()));
        plan = format!("/Outlines {racine} 0 R");
    }
    let li = |v: &[String]| v.iter().map(|t| format!("<rdf:li>{}</rdf:li>", xml(t))).collect::<String>();
    let mut x = String::from("<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:prism=\"http://prismstandard.org/namespaces/basic/2.0/\">");
    if !f.titre.is_empty() { x += &format!("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:title>", xml(&f.titre)); }
    if !f.auteurs.is_empty() { x += &format!("<dc:creator><rdf:Seq>{}</rdf:Seq></dc:creator>", li(&f.auteurs)); }
    if !f.editeur.is_empty() { x += &format!("<dc:publisher><rdf:Bag>{}</rdf:Bag></dc:publisher>", li(std::slice::from_ref(&f.editeur))); }
    if !f.langue.is_empty() { x += &format!("<dc:language><rdf:Bag>{}</rdf:Bag></dc:language>", li(std::slice::from_ref(&f.langue))); }
    if !f.date.is_empty() { x += &format!("<dc:date><rdf:Seq>{}</rdf:Seq></dc:date>", li(std::slice::from_ref(&f.date))); }
    if !f.isbn.is_empty() { x += &format!("<dc:identifier>urn:isbn:{0}</dc:identifier><prism:isbn>{0}</prism:isbn>", xml(&f.isbn)); }
    x += "</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>";
    let meta = pdf.flux("/Type/Metadata/Subtype/XML", x.as_bytes());
    let langue = if f.langue.is_empty() { String::new() } else { format!("/Lang{}", chaine(&f.langue)) };
    let racine = pdf.ajouter(format!("<</Type/Catalog/Pages {arbre} 0 R/Metadata {meta} 0 R{plan}{langue}>>"));
    let mut i = String::from("<<");
    if !f.titre.is_empty() { i += &format!("/Title{}", chaine(&f.titre)); }
    if !f.auteurs.is_empty() { i += &format!("/Author{}", chaine(&f.auteurs.join(", "))); }
    if !f.sujet.is_empty() { i += &format!("/Subject{}", chaine(&f.sujet)); }
    let infos = pdf.ajouter(i + ">>");
    pdf.finir(racine, infos)
}

// Rasterise les icones (SVG) en masques alpha a plusieurs tailles,
// embarques dans l'executable : aucune bibliotheque SVG au moment de l'execution.
use std::{env, fs, path::Path};

const NOMS: &[&str] = &["barre", "dossier", "fichier", "croix", "clavier", "fen-min", "fen-max", "fen-rest", "fen-fermer", "ajouter", "reglages", "fichier-plus", "dossier-plus", "chevron-d", "chevron-b", "nuage", "maj"];
const TAILLES: &[u32] = &[16, 18, 20, 22, 23, 24, 27, 28, 30, 31, 32, 36, 40, 48, 50, 54, 60, 70, 80];

fn main() {
    println!("cargo:rerun-if-changed=../../assets/logo/yorg.ico");
    embed_resource::compile("yorg.rc", embed_resource::NONE).manifest_optional().unwrap();
    let src = Path::new("../../assets/icones");
    let mut out = String::from("pub static ICONES: &[(&str, u32, &[u8])] = &[\n");
    let opt = resvg::usvg::Options::default();
    for nom in NOMS {
        let chemin = src.join(format!("{nom}.svg"));
        println!("cargo:rerun-if-changed={}", chemin.display());
        let data = fs::read(&chemin).expect("icone");
        let arbre = resvg::usvg::Tree::from_data(&data, &opt).expect("svg");
        for &t in TAILLES {
            let mut pm = resvg::tiny_skia::Pixmap::new(t, t).unwrap();
            let k = t as f32 / arbre.size().width();
            resvg::render(&arbre, resvg::tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
            let alpha: Vec<String> = pm.data().chunks(4).map(|p| p[3].to_string()).collect();
            out += &format!("    (\"{nom}\", {t}, &[{}]),\n", alpha.join(","));
        }
    }
    out += "];\n";
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("icones.rs"), out).unwrap();
}

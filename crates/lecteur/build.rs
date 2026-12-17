fn main() {
    // Icone Yorg de l'executable (ressource 1, chargee aussi par GPUI pour la fenetre).
    println!("cargo:rerun-if-changed=../../assets/logo/yorg.ico");
    embed_resource::compile("yorg.rc", embed_resource::NONE).manifest_optional().unwrap();
}

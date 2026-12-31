fn main() {
    println!("cargo:rerun-if-changed=assets/icone.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("assets/icone.ico").set("ProductName", "Assistência Remota").set("FileDescription", "Assistência Remota").set_language(0x0416);
    r.compile().expect("ícone do executável");
}

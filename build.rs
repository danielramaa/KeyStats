//! Embebe no executável o `res/app.manifest` (Common Controls v6 + DPI per-monitor v2), o
//! ícone e a informação de versão (`res/app.rc`).

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=res/app.manifest");

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("res")
        .join("app.manifest");

    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
    // O trustInfo já está no manifest; sem isto o linker juntava um segundo.
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");

    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.ico");
    embed_resource::compile("res/app.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("não foi possível compilar res/app.rc");
}

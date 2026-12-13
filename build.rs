//! Embeds `res/app.manifest` (Common Controls v6 + per-monitor DPI v2), the icon and the
//! version information (`res/app.rc`) into the executable.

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
    // The trustInfo is already in the manifest; without this the linker would add a second one.
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");

    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.ico");
    embed_resource::compile("res/app.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("could not compile res/app.rc");
}

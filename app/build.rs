//! Embeds the application icon in the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=openglow.rc");
    println!("cargo:rerun-if-changed=icons/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("openglow.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("embed the application icon");
    }
}

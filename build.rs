//! Embeds the icon and version information into the Windows executable.

#[path = "build-support/resource.rs"]
mod resource;

fn main() {
    println!("cargo:rerun-if-changed=assets/rustyslide.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build-support/resource.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-env-changed=RC_PATH");
    println!("cargo:rerun-if-env-changed=WindowsSdkVerBinPath");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        resource::embed()
            .expect("could not embed the icon and version (needs rc.exe from the Windows SDK)");
    }
}

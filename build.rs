//! Embeds the icon and version information into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=assets/rustyslide.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/rustyslide.ico")
            .compile()
            .expect("could not embed the icon (needs rc.exe from the Windows SDK)");
    }
}

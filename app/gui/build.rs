// Windows: embeds assets/icon.ico in the .exe (Explorer, taskbar, window corner).
// macOS has no exe icon: main.rs sets the Dock icon at start instead.
fn main() {
    println!("cargo::rerun-if-changed=assets/icon.rc");
    println!("cargo::rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/icon.rc", embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
}

//! Embeds the app icon, name and version into the Windows executable, so Explorer and the
//! taskbar show them.

// The names live in the model crate, which a build script cannot depend on.
include!("../daw-model/src/brand.rs");

fn main() {
    // The build script runs on the host, so ask for the target, which differs when cross-compiling.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resources = winresource::WindowsResource::new();
    resources.set_icon("assets/app.ico");
    resources.set("ProductName", APP_NAME);
    resources.set("FileDescription", APP_NAME);
    if let Err(error) = resources.compile() {
        panic!("could not embed the Windows resources: {error}");
    }
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=../daw-model/src/brand.rs");
}

//! Embeds the app icon into the Windows executable. Other platforms take the
//! icon from `Options::icon` at runtime (or from an app bundle).

#[cfg(windows)]
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/icon.ico");
    resource.set("ProductName", "Terminal");
    resource.set("FileDescription", "Terminal");
    if let Err(error) = resource.compile() {
        println!("cargo:warning=could not embed the Windows icon: {error}");
    }
}

#[cfg(not(windows))]
fn main() {}

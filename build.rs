// Embeds the app icon and version info into the Windows .exe.
// If embedding fails for any reason the build still succeeds (the exe just has the default icon).

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Cascade Tile Scanner");
        res.set("FileDescription", "Cascade Tile Scanner");
        res.set("LegalCopyright", "Unofficial community tool. Not affiliated with Digital Extremes.");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the icon: {e}");
        }
    }
}

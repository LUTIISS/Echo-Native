//! Gives Echo.exe its icon and name in the Explorer.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../../assets/icon.ico");
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("../../assets/icon.ico").set("ProductName", "Echo").set("FileDescription", "Echo");
        // Without the icon the program still works, so this does not stop a build.
        if let Err(error) = resource.compile() {
            println!("cargo::warning=no icon: {error}");
        }
    }
}

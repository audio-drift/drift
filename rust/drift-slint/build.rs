//! Compiles `ui/main.slint` to Rust (`fluent-dark` styles the search field and
//! the lists) and, building on Windows for Windows, puts Drift's icon in the
//! executable as resource 1, which the window and the tray load, with its name
//! and version.

fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent-dark".into());
    slint_build::compile_with_config("ui/main.slint", config).expect("ui/main.slint compiles");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && cfg!(windows) {
        println!("cargo:rerun-if-changed=../../pkgbuild/drift.ico");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon_with_id("../../pkgbuild/drift.ico", "1");
        // Task Manager and Explorer name the process by these, not by the crate.
        resource.set("FileDescription", "Drift");
        resource.set("ProductName", "Drift");
        resource.set("InternalName", "drift");
        resource.set("OriginalFilename", "drift.exe");
        resource.set("CompanyName", "audio-drift");
        resource.compile().expect("drift.ico goes in drift.exe");
    }
}

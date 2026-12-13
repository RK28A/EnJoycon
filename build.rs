fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/icon.ico")
        .set("ProductName", "EnJoycon")
        .set("FileDescription", "EnJoycon")
        .set("OriginalFilename", "EnJoycon.exe")
        .set("InternalName", "EnJoycon");
    resource.compile().expect("ressources Windows");
}

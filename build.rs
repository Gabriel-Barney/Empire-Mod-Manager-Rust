fn main() {
    println!("cargo:rerun-if-changed=assets/empire-mod-manager.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = std::env::var("CARGO_PKG_VERSION").unwrap();
        let mut parts = version.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
        let (major, minor, patch) = (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        );
        // The updater reads this resource to confirm a package matches its release.
        let packed = (major << 48) | (minor << 32) | (patch << 16);
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/empire-mod-manager.ico")
            .set("ProductName", "Empire Mod Manager")
            .set("FileDescription", "Empire Mod Manager")
            .set("InternalName", "EmpireModManager")
            .set("OriginalFilename", "EmpireModManager.exe")
            .set("LegalCopyright", "Empire Mod Manager contributors")
            .set_version_info(winresource::VersionInfo::FILEVERSION, packed)
            .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed);
        resource.compile().expect("compile Windows resources");
    }
}

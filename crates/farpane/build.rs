//! Gives the program its icon and version, and has it export the variable that
//! keeps RivaTuner's overlay out of it.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        println!("cargo:rustc-link-arg-bins=/EXPORT:RTSSHooksCompatibility,DATA");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        println!("cargo:rerun-if-changed=farpane.rc");
        println!("cargo:rerun-if-changed=icons/farpane.ico");
        let part = |name| std::env::var(format!("CARGO_PKG_VERSION_{name}")).unwrap_or_default();
        let (major, minor, patch) = (part("MAJOR"), part("MINOR"), part("PATCH"));
        let version = [
            format!("VERSION_NUMBERS={major},{minor},{patch},0"),
            format!("VERSION_TEXT=\"{}\"", env!("CARGO_PKG_VERSION")),
        ];
        embed_resource::compile("farpane.rc", version)
            .manifest_required()
            .expect("the icon and version should compile");
    }
}

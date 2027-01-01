fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=res/orbit.rc");
    println!("cargo:rerun-if-changed=res/orbit.manifest");
    println!("cargo:rerun-if-changed=res/orbit.ico");
    embed_resource::compile("res/orbit.rc", embed_resource::NONE).manifest_required().unwrap();
    // Take every DLL the program names from Windows' own folder. See `src/system.rs`.
    if std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc") {
        println!("cargo:rustc-link-arg=/DEPENDENTLOADFLAG:0x800");
        // Loaded when first used, after `main` has set where DLLs come from.
        for dll in ["wtsapi32.dll", "powrprof.dll"] {
            println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}");
        }
        println!("cargo:rustc-link-arg=delayimp.lib");
        println!("cargo:rustc-link-arg=/IGNORE:4199"); // Orbit's tests may use neither.
    }
}

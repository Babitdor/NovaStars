use std::path::PathBuf;

fn main() {
    tauri_build::build();
    link_resource_into_tests();
    delay_load_directml();
}

/// tauri-build's resource — icon, version information and, critically, the **comctl32 v6
/// manifest** — is linked with `cargo:rustc-link-arg-bins`, so package *binaries* get it but test
/// harnesses do not. A manifest-less harness binds comctl32 5.82, whose exports lack
/// `TaskDialogIndirect` and the subclassing set, and every test dies with 0xC0000139 before
/// `main` runs. The test builds name this library with a conditional `#[link]` attribute; this
/// search path lets that link resolve without linking the resource a second time into the app.
#[cfg(windows)]
fn link_resource_into_tests() {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    if out_dir.join("resource.lib").is_file() {
        println!("cargo:rustc-link-search=native={}", out_dir.display());
    }
}

#[cfg(not(windows))]
fn link_resource_into_tests() {}

/// ort's prebuilt ONNX Runtime imports `DirectML.dll` on Windows even when only the CPU provider
/// is used, and the copy ort's build script ships lands in the profile directory — which the
/// loader reaches only after System32, whose older inbox copy lacks the entry points ort needs.
/// Delay-loading defers the resolution to first use: the CPU path never calls a DirectML symbol,
/// so the DLL is simply never loaded.
#[cfg(windows)]
fn delay_load_directml() {
    println!("cargo:rustc-link-arg=/DELAYLOAD:DirectML.dll");
    println!("cargo:rustc-link-arg=delayimp.lib");
}

#[cfg(not(windows))]
fn delay_load_directml() {}

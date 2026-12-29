//! Says for which targets there is an ONNX Runtime (`cfg(onnxruntime)`), and
//! lets the program find the library that comes with it. On Windows, puts the
//! icon into the program file.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(onnxruntime)");

    let target = |name: &str| std::env::var(format!("CARGO_CFG_TARGET_{name}")).unwrap_or_default();
    let (os, arch, env) = (target("OS"), target("ARCH"), target("ENV"));
    if os == "windows" {
        println!("cargo::rerun-if-changed=assets/icon/booru-manager.ico");
        embed_resource::compile("assets/icon/windows.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("the program's icon could not be compiled");
    }
    // The same targets as in Cargo.toml.
    let origin = match (os.as_str(), arch.as_str(), env.as_str()) {
        ("macos", "aarch64", _) => Some("@executable_path"),
        ("linux", "x86_64", "gnu") => Some("$ORIGIN"),
        // Windows looks beside the program by itself.
        ("windows", "x86_64", "msvc") => None,
        _ => return,
    };
    println!("cargo::rustc-cfg=onnxruntime");
    // WebGPU (DirectML on Windows) is in a library of its own, which is put
    // beside the program.
    if let Some(origin) = origin {
        println!("cargo::rustc-link-arg=-Wl,-rpath,{origin}");
    }
}

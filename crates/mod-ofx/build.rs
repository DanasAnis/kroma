use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/ofx_trampoline.c");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let src = PathBuf::from("src/ofx_trampoline.c");
    let target = env::var("TARGET").unwrap_or_default();

    if target.contains("msvc") {
        let obj = out_dir.join("ofx_trampoline.obj");
        let lib = out_dir.join("ofx_trampoline.lib");
        let status = Command::new("cl.exe")
            .args(["/nologo", "/O2", "/c", &src.to_string_lossy(), &format!("/Fo{}", obj.display())])
            .status()
            .expect("Failed to run cl.exe for ofx_trampoline.c");
        assert!(status.success(), "cl.exe failed compiling ofx_trampoline.c");
        let status = Command::new("lib.exe")
            .args(["/nologo", &format!("/OUT:{}", lib.display()), &obj.to_string_lossy()])
            .status()
            .expect("Failed to run lib.exe");
        assert!(status.success(), "lib.exe failed archiving ofx_trampoline.lib");
    } else {
        let obj = out_dir.join("ofx_trampoline.o");
        let lib = out_dir.join("libofx_trampoline.a");
        let cc = env::var("CC").unwrap_or_else(|_| "cc".into());
        let status = Command::new(&cc)
            .args(["-O2", "-fPIC", "-std=c99", "-c", &src.to_string_lossy(), "-o", &obj.to_string_lossy()])
            .status()
            .expect("Failed to invoke C compiler for ofx_trampoline.c");
        assert!(status.success(), "C compiler failed compiling ofx_trampoline.c");
        let status = Command::new("ar")
            .args(["rcs", &lib.to_string_lossy(), &obj.to_string_lossy()])
            .status()
            .expect("Failed to invoke ar for libofx_trampoline.a");
        assert!(status.success(), "ar failed creating libofx_trampoline.a");
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=ofx_trampoline");
}

//! Intègre l'icône dans glassdrop.exe : compile glassdrop.rc avec rc.exe du
//! SDK Windows et passe le .res à l'éditeur de liens. Sans SDK, l'exe garde
//! l'icône par défaut.
use std::path::PathBuf;
use std::process::Command;

fn rc_exe() -> Option<PathBuf> {
    let base = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&base).ok()?
        .filter_map(|e| e.ok().map(|e| e.path().join("x64").join("rc.exe")))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop()
}

fn main() {
    println!("cargo:rerun-if-changed=glassdrop.rc");
    println!("cargo:rerun-if-changed=../assets/glassdrop.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let Some(rc) = rc_exe() else {
        println!("cargo:warning=rc.exe introuvable : exe sans icône");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("glassdrop.res");
    let ok = Command::new(rc).args(["/nologo", "/fo"]).arg(&out).arg("glassdrop.rc").status().map(|s| s.success()).unwrap_or(false);
    if ok {
        println!("cargo:rustc-link-arg-bins={}", out.display());
    } else {
        println!("cargo:warning=échec de rc.exe : exe sans icône");
    }
}

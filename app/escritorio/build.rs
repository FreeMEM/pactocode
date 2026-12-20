use std::process::Command;

/// Lo que `git` dice de la copia que se compila, o None si no hay git o no es un repositorio.
fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|t| !t.is_empty())
}

fn main() {
    // Ajustes → Acerca de: qué commit se compiló, si llevaba cambios sin commit y cuándo. La versión sola no basta:
    // una copia de trabajo con cambios posteriores a una release diría la misma versión.
    let commit = git(&["rev-parse", "HEAD"]).unwrap_or_default();
    let cambios = git(&["status", "--porcelain", "--untracked-files=no"]).is_some();
    let ahora = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    println!("cargo:rustc-env=PACTOCODE_COMMIT={commit}");
    println!("cargo:rustc-env=PACTOCODE_CAMBIOS={}", if cambios { "1" } else { "" });
    println!("cargo:rustc-env=PACTOCODE_COMPILADO={ahora}");
    // Se vuelve a mirar al cambiar de commit o de rama, y al tocar el código (por los cambios sin commit).
    for p in ["HEAD", "index"] {
        if let Some(f) = git(&["rev-parse", "--git-path", p]) {
            println!("cargo:rerun-if-changed={f}");
        }
    }
    if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]).and_then(|r| git(&["rev-parse", "--git-path", &r])) {
        println!("cargo:rerun-if-changed={r}");
    }
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=../../plantilla.html");
    tauri_build::build()
}

use std::path::Path;
use std::process::Command;

fn main() {
    check_licence_files();
    check_sidecar_libraries();
    tauri_build::build()
}

/// The installer must carry the licence of aria2, its text and its source,
/// plus the UnRAR licence. A missing or empty file would ship a non-compliant
/// package while the build still says OK, so the build stops here instead.
fn check_licence_files() {
    const FILES: [&str; 4] = [
        "../THIRD-PARTY.md",
        "../licenses/aria2-COPYING.txt",
        "../licenses/unrar-license.txt",
        "../licenses/source/aria2-1.37.0.tar.bz2",
    ];

    for file in FILES {
        println!("cargo:rerun-if-changed={file}");
        let size = std::fs::metadata(file).map(|meta| meta.len()).unwrap_or(0);
        if size == 0 {
            panic!(
                "{file} est absent ou vide. L'installateur doit contenir la \
                 licence d'aria2, son texte et sa source : sans ces fichiers, \
                 la distribution n'est pas conforme à la GPL."
            );
        }
    }
}

/// The macOS `aria2c` must depend on macOS alone. A binary built by hand with
/// Homebrew libraries starts on the build machine and nowhere else, and the app
/// would look broken to every other user. `otool -L` lists what the binary
/// needs: every entry must sit in `/usr/lib` or `/System`.
#[cfg(target_os = "macos")]
fn check_sidecar_libraries() {
    let triple = std::env::var("TARGET").unwrap_or_default();
    let path = Path::new("binaries").join(format!("aria2c-{triple}"));
    println!("cargo:rerun-if-changed={}", path.display());

    // A missing sidecar is not this check's business: the app reports it at
    // start with its own message.
    if !path.is_file() {
        return;
    }

    let output = match Command::new("otool").arg("-L").arg(&path).output() {
        Ok(output) => output,
        Err(err) => panic!(
            "otool est introuvable ({err}). Il vient des outils de développement \
             Xcode, nécessaires pour construire l'app."
        ),
    };
    if !output.status.success() {
        panic!("otool a échoué sur {}", path.display());
    }

    let listing = String::from_utf8_lossy(&output.stdout);
    let outside: Vec<&str> = listing
        .lines()
        .skip(1) // first line is the file name
        .filter_map(|line| line.split_whitespace().next())
        .filter(|library| !(library.starts_with("/usr/lib/") || library.starts_with("/System/")))
        .collect();

    if !outside.is_empty() {
        panic!(
            "{} dépend de bibliothèques extérieures à macOS :\n  {}\n\
             L'app ne démarrerait pas sur un autre Mac. Reconstruisez ce binaire \
             avec scripts/build-aria2.sh, qui ne lie que les bibliothèques du \
             système.",
            path.display(),
            outside.join("\n  ")
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn check_sidecar_libraries() {}

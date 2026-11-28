//! The module pages of announce-std's docs list each mock: the real trait (a re-export,
//! or the fallback subtrait before rustc 1.94) and the trampoline (a macro).
//!
//! It runs `cargo doc` and reads the HTML, so it is ignored by default: run it with
//! `cargo test -p announce-std --test rustdoc -- --ignored`. It needs a rustdoc that
//! renders re-exported `macro_rules!` macros (1.70 or newer; 1.66 does not).

use std::path::{Path, PathBuf};
use std::process::Command;

/// Traits that every supported rustc has, in core: the derive-named ones (they are the
/// ones that went missing) and one that is not derive-named.
const MOCKS: &[(&str, &str)] = &[
    ("clone", "Clone"),
    ("cmp", "PartialEq"),
    ("cmp", "Eq"),
    ("cmp", "PartialOrd"),
    ("cmp", "Ord"),
    ("default", "Default"),
    ("marker", "Copy"),
    ("fmt", "Debug"),
    ("hash", "Hash"),
    ("iter", "Iterator"),
];

#[test]
#[ignore]
fn module_pages_list_the_mocks() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("rustdoc");
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .args(["doc", "--no-deps", "-p", "announce-std", "--target-dir"])
        .arg(&target)
        .current_dir(manifest)
        .status()
        .expect("cannot run cargo doc");
    assert!(status.success(), "cargo doc failed");
    let doc = target.join("doc").join("announce_std");
    let mut missing = Vec::new();
    for (module, name) in MOCKS {
        let dir = doc.join(module);
        let page = std::fs::read_to_string(dir.join("index.html")).unwrap();
        // The real trait: a `pub use` line that links to a trait of that name, or the
        // fallback subtrait (its own page).
        let link = format!(">{}</a>", name);
        let reexported = page.split("<code>").any(|code| {
            let code = code.split("</code>").next().unwrap_or("");
            code.starts_with("pub use ") && code.contains("class=\"trait\"") && code.contains(&link)
        });
        if !reexported && !dir.join(format!("trait.{}.html", name)).exists() {
            missing.push(format!("{}::{} (trait)", module, name));
        }
        // The trampoline.
        if !dir.join(format!("macro.{}.html", name)).exists() {
            missing.push(format!("{}::{}! (macro)", module, name));
        }
    }
    assert!(missing.is_empty(), "not in the docs: {:?}", missing);
}

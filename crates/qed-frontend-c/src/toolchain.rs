//! Finding a Clang that can load the plugin, and the plugin itself.

use crate::Error;
use std::path::{Path, PathBuf};
use tracing::debug;

/// The two binaries lowering needs.
#[derive(Clone, Debug)]
pub struct Toolchain {
    /// A Clang that supports `-fplugin`. Not every `clang` on a machine does —
    /// Apple's `/usr/bin/clang` notably does not, and it is first on `PATH` on
    /// every Mac.
    pub clang: PathBuf,
    /// The built plugin, `qed-emit-ir.{so,dylib}`.
    pub plugin: PathBuf,
}

impl Toolchain {
    /// Find a usable toolchain, or say precisely what is missing.
    ///
    /// `QED_CLANG` and `QED_PLUGIN` override discovery, which is what the
    /// scripts in `scripts/` already honour — one mechanism, so a setup that
    /// works for the scripts works for the binary.
    pub fn discover() -> Result<Toolchain, Error> {
        let clang = find_clang().ok_or_else(|| {
            Error::NoToolchain(
                "no Clang with plugin support on PATH. Set QED_CLANG, or install LLVM \
                 (`brew install llvm` on macOS — Apple's /usr/bin/clang cannot load plugins)"
                    .to_string(),
            )
        })?;
        let plugin = find_plugin().ok_or_else(|| {
            Error::NoToolchain(
                "the Clang plugin is not built. Run ./scripts/setup.sh, or set QED_PLUGIN"
                    .to_string(),
            )
        })?;
        debug!(clang = %clang.display(), plugin = %plugin.display(), "toolchain");
        Ok(Toolchain { clang, plugin })
    }
}

fn find_clang() -> Option<PathBuf> {
    if let Ok(from_env) = std::env::var("QED_CLANG") {
        let path = PathBuf::from(from_env);
        return path.is_file().then_some(path);
    }
    // Homebrew LLVM first, then distribution packages. Deliberately *not*
    // bare `clang` from PATH: on macOS that is Apple's, which builds fine and
    // then refuses `-fplugin`, producing a confusing failure per unit rather
    // than one clear message here.
    let candidates = [
        "/opt/homebrew/opt/llvm/bin/clang",
        "/usr/local/opt/llvm/bin/clang",
        "/usr/lib/llvm/bin/clang",
        "/usr/bin/clang-20",
        "/usr/bin/clang-19",
        "/usr/bin/clang-18",
        "/usr/bin/clang-17",
    ];
    candidates
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

fn find_plugin() -> Option<PathBuf> {
    if let Ok(from_env) = std::env::var("QED_PLUGIN") {
        let path = PathBuf::from(from_env);
        return path.is_file().then_some(path);
    }
    let root = repo_root()?;
    ["so", "dylib"]
        .iter()
        .map(|ext| root.join(format!("clang-plugin/build/qed-emit-ir.{ext}")))
        .find(|path| path.is_file())
}

/// Walk up from the executable looking for the repository.
///
/// Only useful while QED runs from its own build tree; an installed binary
/// will be given `QED_PLUGIN`, or will ship the plugin beside itself.
fn repo_root() -> Option<PathBuf> {
    let mut dir: PathBuf = std::env::current_exe().ok()?;
    while dir.pop() {
        if dir.join("clang-plugin").is_dir() && dir.join("Cargo.toml").is_file() {
            return Some(dir);
        }
    }
    let cwd = std::env::current_dir().ok()?;
    let mut dir: &Path = &cwd;
    loop {
        if dir.join("clang-plugin").is_dir() && dir.join("Cargo.toml").is_file() {
            return Some(dir.to_path_buf());
        }
        dir = dir.parent()?;
    }
}

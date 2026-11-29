//! Files on disk (desktop only): the default tree file and the pattern library.
//!
//! Everything lives in one data directory so the desktop app, the command line tool and
//! the MCP server share it:
//!
//! * Linux: `~/.local/share/xmastree/`
//! * macOS: `~/Library/Application Support/xmastree/`
//! * Windows: `%APPDATA%\xmastree\data\`
//!
//! Set `XMASTREE_HOME` to use another directory.

use std::path::{Path, PathBuf};

use crate::layout::Project;
use crate::pattern::{Pattern, builtin_patterns, slug};

pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("XMASTREE_HOME") {
        return PathBuf::from(p);
    }
    directories::ProjectDirs::from("", "", "xmastree")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".xmastree"))
}

/// The tree file the app saves to automatically and the MCP server reads.
pub fn default_project_path() -> PathBuf {
    data_dir().join("tree.yaml")
}

/// Where the running desktop app advertises its MCP endpoint.
pub fn gui_lock_path() -> PathBuf {
    data_dir().join("app.json")
}

pub fn load_project(path: &Path) -> Result<Project, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("tree.yaml");
    Project::from_any(&text, name)
}

pub fn save_project(path: &Path, project: &Project) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    }
    let text = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv")) {
        project.coords_csv()
    } else {
        project.to_yaml()
    };
    // Write atomically so a reader never sees half a file.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("Cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

/// User patterns stored as `.rhai` files, plus the built-in examples.
#[derive(Clone, Debug)]
pub struct Library {
    dir: PathBuf,
}

impl Default for Library {
    fn default() -> Self {
        Self::open(data_dir().join("patterns"))
    }
}

impl Library {
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Saved patterns (newest first), without the built-ins.
    pub fn user_patterns(&self) -> Vec<Pattern> {
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut items: Vec<(std::time::SystemTime, Pattern)> = rd
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "rhai"))
            .filter_map(|e| {
                let path = e.path();
                let src = std::fs::read_to_string(&path).ok()?;
                let stem = path.file_stem()?.to_string_lossy().to_string();
                let modified = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                Some((modified, Pattern::from_source(&src, &stem)))
            })
            .collect();
        items.sort_by(|a, b| b.0.cmp(&a.0));
        items.into_iter().map(|(_, p)| p).collect()
    }

    /// User patterns followed by the built-in examples.
    pub fn all(&self) -> Vec<Pattern> {
        let mut v = self.user_patterns();
        v.extend(builtin_patterns());
        v
    }

    /// Find a pattern by name or file name (case-insensitive). User patterns win.
    pub fn find(&self, name: &str) -> Option<Pattern> {
        let wanted = slug(name.trim_end_matches(".rhai"));
        self.all().into_iter().find(|p| slug(&p.name) == wanted)
    }

    pub fn save(&self, pattern: &Pattern) -> Result<PathBuf, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("Cannot create {}: {e}", self.dir.display()))?;
        let path = self.dir.join(pattern.file_name());
        std::fs::write(&path, pattern.to_source()).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        Ok(path)
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let path = self.dir.join(format!("{}.rhai", slug(name)));
        std::fs::remove_file(&path).map_err(|e| format!("Cannot delete {}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_find_delete() {
        let dir = std::env::temp_dir().join(format!("xmastree-lib-test-{}", std::process::id()));
        let lib = Library::open(&dir);
        let mut p = Pattern::new("My Test Pattern", "fn pixel(led, t) { RED }\n");
        p.description = "red".into();
        lib.save(&p).unwrap();
        let found = lib.find("my test pattern").unwrap();
        assert_eq!(found.code, p.code);
        assert_eq!(found.description, "red");
        assert!(lib.find("Fireworks").unwrap().builtin);
        lib.delete("My Test Pattern").unwrap();
        assert!(lib.find("my-test-pattern").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}

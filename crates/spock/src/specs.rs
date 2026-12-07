//! Recursive source discovery shared by `check`, `test` and `fmt`.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// The project-local model suite; explicit paths never use this default.
const DEFAULT_DIR: &str = "spec";

pub(crate) struct SpecFile {
    path: PathBuf,
    explicit: bool,
}

impl SpecFile {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

pub(crate) enum Task {
    FileError {
        spec: String,
        message: String,
        detail: String,
        location: Option<spock_report::json::Location>,
    },
    Model {
        spec: String,
        source: String,
        model: String,
    },
}

pub(crate) fn default_files() -> Result<Vec<SpecFile>, String> {
    directory_files(Path::new(DEFAULT_DIR))
}

fn directory_files(root: &Path) -> Result<Vec<SpecFile>, String> {
    let mut paths = Vec::new();
    walk_dir(root, &mut paths)?;
    paths.sort();
    Ok(paths.into_iter().map(|path| SpecFile { path, explicit: false }).collect())
}

pub(crate) fn discover_files(roots: &[PathBuf]) -> Result<Vec<SpecFile>, String> {
    let mut found = Vec::new();
    for root in roots {
        if !root.exists() {
            return Err(format!("{}: no such file or directory", root.display()));
        }
        if root.is_file() {
            found.push(SpecFile { path: root.clone(), explicit: true });
        } else if root.is_dir() {
            found.extend(directory_files(root)?);
        }
    }
    Ok(found)
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| format!("{}: {e}", path.display()))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // Do not follow directory symlinks: a suite can link back to one of its parents.
        if kind.is_dir() {
            if name.starts_with('.') || matches!(name.as_ref(), "target" | "node_modules" | "dist")
            {
                continue;
            }
            walk_dir(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("spock")
            && (kind.is_file() || (kind.is_symlink() && !path.is_dir()))
        {
            out.push(path);
        }
    }
    Ok(())
}

pub(crate) fn collect_tasks(files: &[SpecFile], filter: Option<&str>, color: bool) -> Vec<Task> {
    let mut tasks = Vec::new();
    for file in files {
        let spec = display_path(&file.path);
        let source = match fs::read_to_string(&file.path) {
            Ok(s) => s,
            Err(err) => {
                tasks.push(Task::FileError {
                    spec: spec.clone(),
                    message: err.to_string(),
                    detail: format!("{spec}: {err}\n"),
                    location: None,
                });
                continue;
            }
        };
        let parsed = match spock_syntax::parse(&source) {
            Ok(f) => f,
            Err(diag) => {
                let detail =
                    spock_report::diagnostics(std::slice::from_ref(&diag), &spec, &source, color);
                let location = Some(spock_report::json::Location::at(&spec, &source, diag.span.lo));
                tasks.push(Task::FileError { spec, message: diag.message, detail, location });
                continue;
            }
        };
        let models = spock_types::models(&parsed);
        if models.is_empty() {
            if file.explicit {
                tasks.push(Task::FileError {
                    spec: spec.clone(),
                    message: "this file has no model".into(),
                    detail: format!("{spec}: this file has no model\n"),
                    location: None,
                });
            }
            continue;
        }
        for model in models {
            let label = format!("{spec} {model}");
            if filter.is_some_and(|f| !label.contains(f)) {
                continue;
            }
            tasks.push(Task::Model { spec: spec.clone(), source: source.clone(), model });
        }
    }
    tasks
}

fn display_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    s.strip_prefix("./").unwrap_or(&s).to_owned()
}

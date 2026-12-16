//! The dependency name a host's bundle carries in a lock.
//!
//! Config reserves the prefix, so no package or project dependency can share it.

use std::path::Path;

use crate::layer::HOST_PREFIX as SOURCE_PREFIX;

/// `_provided-<provider>`.
pub(crate) fn source_name(provider: &str) -> String {
    format!("{SOURCE_PREFIX}{provider}")
}

/// `path` for a message. A host bundle's files sit outside the project, so they read as
/// `<host>/<path under the bundle>`.
pub(crate) fn display_path(source_name: &str, root: &Path, path: &Path) -> String {
    if crate::layer::is_host(source_name) {
        let relative = path.strip_prefix(root).unwrap_or(path);
        Path::new(&crate::layer::source_label(source_name))
            .join(relative)
            .display()
            .to_string()
    } else {
        path.display().to_string()
    }
}

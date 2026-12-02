//! File-system adapters used by archive ingestion and cleanup.

pub mod delete;
pub mod monitor;

pub(crate) fn is_trash_path(path: &std::path::Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == ".otamoryx-trash")
}

#[cfg(test)]
mod tests {
    use super::is_trash_path;
    use std::path::Path;

    #[test]
    fn trash_paths_match_only_complete_directory_components() {
        for path in [
            ".otamoryx-trash",
            ".otamoryx-trash/book.zip",
            "comics/.otamoryx-trash/book.cbz",
            "/comics/.otamoryx-trash/nested/book.zip",
        ] {
            assert!(is_trash_path(Path::new(path)), "{path}");
        }
        for path in [
            "comics/book.zip",
            "comics/.otamoryx-trash-backup/book.zip",
            "comics/12345678-1234-4234-8234-123456789abc.zip",
        ] {
            assert!(!is_trash_path(Path::new(path)), "{path}");
        }
    }
}

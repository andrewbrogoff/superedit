//! Recognises the pages and assets of coverage.py so writing them does not make a test run stale.
//! A project can keep source files in a directory with the same name as the report.

use std::ffi::OsStr;
use std::path::Path;

pub(super) fn contains(path: &Path) -> bool {
    let Some(file) = path.file_name().and_then(OsStr::to_str) else { return false };
    if path.parent().and_then(Path::file_name) != Some(OsStr::new("htmlcov")) {
        return file == "htmlcov";
    }
    if matches!(file, ".gitignore" | "status.json" | "index.html" | "class_index.html" | "function_index.html") {
        return true;
    }
    let Some((stem, extension)) = file.rsplit_once('.') else { return false };
    if extension == "html" {
        // A source in a subfolder has a directory fingerprint before the name.
        let page = stem.strip_prefix("z_").and_then(|rest| rest.split_once('_'));
        return stem.ends_with("_py") || page.is_some_and(|(code, name)| fingerprint(code, 16) && !name.is_empty());
    }
    let asset = match stem.split_once("_cb_") {
        Some((name, code)) if fingerprint(code, 8) => name,
        _ => stem,
    };
    matches!((asset, extension), ("style", "css") | ("coverage_html", "js") | ("favicon_32" | "keybd_closed", "png"))
}

fn fingerprint(code: &str, size: usize) -> bool {
    code.len() == size && code.bytes().all(|byte| byte.is_ascii_hexdigit())
}

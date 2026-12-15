//! Reads the text of a document on this computer. Nothing is sent anywhere and the text is
//! never written to disk or to a log.

use std::path::Path;

/// PDFs larger than this are left alone: reading them would take too long.
const LIMIT: u64 = 40 * 1024 * 1024;

pub fn can_read(file: &Path) -> bool {
    file.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

/// The text of the first three pages, or `None` when the file cannot be read (locked,
/// damaged, too large, or a scan with no text in it).
pub fn text(file: &Path) -> Option<String> {
    if !can_read(file) || std::fs::metadata(file).ok()?.len() > LIMIT {
        return None;
    }
    let path = file.to_path_buf();
    // The PDF reader can panic on a damaged file. That must not take the scan down with it.
    let pages = std::panic::catch_unwind(move || pdf_extract::extract_text_by_pages(&path)).ok()?.ok()?;
    Some(pages.into_iter().take(3).collect::<Vec<_>>().join("\n"))
}

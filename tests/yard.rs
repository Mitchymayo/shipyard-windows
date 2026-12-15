//! Tries the whole thing on a scratch folder: scan, accept, undo. On Windows this includes
//! moving an installer to the real Recycle Bin and taking it back out.

use shipyard::yard::{Proposal, Yard};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A one-page PDF with the given lines of text, built by hand.
fn pdf(lines: &[&str]) -> Vec<u8> {
    let mut stream = String::from("BT /F1 12 Tf 72 720 Td 14 TL\n");
    for line in lines {
        stream += &format!("({line}) Tj T*\n");
    }
    stream += "ET";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{stream}\nendstream", stream.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string(),
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out += &format!("{} 0 obj\n{body}\nendobj\n", i + 1);
    }
    let xref = out.len();
    out += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for at in offsets {
        out += &format!("{at:010} 00000 n \n");
    }
    out += &format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1);
    out.into_bytes()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("shipyard-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for sub in ["dl", "docs", "apps"] {
        fs::create_dir_all(dir.join(sub)).unwrap();
    }
    dir
}

fn yard(dir: &Path) -> Yard {
    Yard::new(dir.join("dl"), dir.join("docs"), Some(dir.join("apps")), dir.join("state").join("state.json"))
}

fn later() -> SystemTime {
    SystemTime::now() + Duration::from_secs(10)
}

#[test]
fn documents_are_renamed_moved_and_put_back() {
    let dir = scratch("docs");
    let invoice = dir.join("dl").join("scan0004.pdf");
    fs::write(&invoice, pdf(&["ACME TOOLS", "Invoice", "Invoice date: March 3, 2026", "Total 41.20", "Thank you for your order"])).unwrap();
    fs::write(dir.join("dl").join("holiday plans.pdf"), pdf(&["Some notes about a trip"])).unwrap();
    fs::write(dir.join("dl").join("movie.mp4"), b"not a document").unwrap();
    fs::write(dir.join("dl").join("half.crdownload"), b"still downloading").unwrap();

    let mut y = yard(&dir);
    let found = y.scan(later());
    assert!(!found.settled, "a download in progress means look again");
    assert_eq!(found.proposals.len(), 1, "{:?}", found.proposals);
    let offer = found.proposals[0].clone();
    assert_eq!(offer.name.as_deref(), Some("2026-03-03 Invoice.pdf"));
    let target = dir.join("docs").join("Receipts and Invoices").join("2026");
    assert_eq!(offer.folder.as_deref(), Some(target.as_path()));

    y.accept(&offer).unwrap();
    assert!(target.join("2026-03-03 Invoice.pdf").exists());
    assert!(!invoice.exists());

    // The record survives a restart.
    let mut y = yard(&dir);
    assert_eq!(y.history.len(), 1);
    let mv = y.history[0].clone();
    y.undo(&mv).unwrap();
    assert!(invoice.exists());
    assert!(y.history.is_empty());

    // A move whose file has since been deleted leaves the list.
    let offer = y.scan(later()).proposals.remove(0);
    let moved = y.accept(&offer).unwrap();
    y.prune_history();
    assert_eq!(y.history.len(), 1, "still there, so still listed");
    fs::remove_file(&moved).unwrap();
    y.prune_history();
    assert!(y.history.is_empty(), "gone for good, so no longer listed");
    fs::write(&invoice, pdf(&["ACME TOOLS", "Invoice", "Invoice date: March 3, 2026", "Total 41.20", "Thank you for your order"])).unwrap();

    // A skipped file is not offered again, until it changes.
    let again = y.scan(later()).proposals;
    assert_eq!(again.len(), 1);
    y.skip(&again[0]);
    assert!(y.scan(later()).proposals.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_offer_for_a_replaced_file_is_refused() {
    let dir = scratch("stale");
    let file = dir.join("dl").join("scan1.pdf");
    fs::write(&file, pdf(&["Invoice", "Invoice date: 2026-01-05", "Total 10.00"])).unwrap();
    let mut y = yard(&dir);
    let offer = y.scan(later()).proposals.remove(0);
    fs::write(&file, pdf(&["Something else entirely, and longer than before"])).unwrap();
    assert!(y.accept(&offer).is_err());
    assert!(file.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn only_an_installer_older_than_its_app_is_offered() {
    let dir = scratch("apps");
    let old = dir.join("dl").join("FakeTool-2.1-windows-x64.exe");
    fs::write(&old, b"old installer").unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    fs::create_dir_all(dir.join("apps").join("FakeTool")).unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    fs::write(dir.join("dl").join("FakeTool-9.0-windows-x64.exe"), b"an update not yet run").unwrap();
    fs::write(dir.join("dl").join("OtherTool-1.0.msi"), b"its app is not installed").unwrap();

    let mut y = yard(&dir);
    let found = y.scan(later()).proposals;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].file, old);
    assert_eq!(found[0].app.as_deref(), Some("FakeTool"));

    // Only Windows has the Recycle Bin code. Elsewhere the offer is all that can be checked.
    #[cfg(windows)]
    {
        y.accept(&found[0]).unwrap();
        assert!(!old.exists(), "the installer went to the Recycle Bin");
        let mv = y.history[0].clone();
        assert!(mv.trashed);
        y.prune_history();
        assert_eq!(y.history.len(), 1, "in the Recycle Bin, so still listed");
        y.undo(&mv).unwrap();
        assert!(old.exists(), "the installer came back out of the Recycle Bin");
        assert_eq!(fs::read(&old).unwrap(), b"old installer");
        assert!(y.history.is_empty());
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn files_without_an_offer_are_listed_kept_and_binned() {
    let dir = scratch("others");
    let dl = dir.join("dl");
    for name in ["old.zip", "clip.mp4", "half.mp4.crdownload", ".hidden", "desktop.ini", "offered.pdf", "shot.PNG", "song.mp3", "plans.docx", "tool.exe", "code.rs"] {
        fs::write(dl.join(name), name).unwrap();
        std::thread::sleep(Duration::from_millis(30));
    }
    fs::create_dir(dl.join("a folder")).unwrap();
    let mut y = yard(&dir);
    let offer = Proposal { file: dl.join("offered.pdf"), key: String::new(), app: None, name: None, folder: None, same: None, same_key: None };
    let names = |y: &Yard| -> Vec<String> {
        y.others(std::slice::from_ref(&offer)).iter().map(|i| i.file.file_name().unwrap().to_string_lossy().into_owned()).collect()
    };
    let item = |y: &Yard, name: &str| y.others(&[]).into_iter().find(|i| i.file.ends_with(name)).unwrap();
    let want = ["a folder", "code.rs", "tool.exe", "plans.docx", "song.mp3", "shot.PNG", "clip.mp4", "old.zip"];
    assert_eq!(names(&y), want, "newest first, without offers, hidden files and unfinished downloads");

    let home = |name: &str| y.home(&item(&y, name));
    assert_eq!(home("clip.mp4"), Some(dir.join("Videos")));
    assert_eq!(home("shot.PNG"), Some(dir.join("Pictures")));
    assert_eq!(home("song.mp3"), Some(dir.join("Music")));
    assert_eq!(home("plans.docx"), Some(dir.join("docs")));
    for name in ["old.zip", "tool.exe", "code.rs", "a folder"] {
        assert_eq!(home(name), None, "{name} has no clear home");
    }

    // Keeping never overwrites, and can be undone.
    fs::create_dir_all(dir.join("Videos")).unwrap();
    fs::write(dir.join("Videos").join("clip.mp4"), b"already here").unwrap();
    let clip = item(&y, "clip.mp4");
    let to = y.keep(&clip).unwrap();
    assert!(to.ends_with("clip 2.mp4"), "{to}");
    assert!(!names(&y).contains(&"clip.mp4".to_string()));
    assert!(y.keep(&clip).is_err(), "a second click on the same item does nothing");
    let mv = y.history[0].clone();
    y.undo(&mv).unwrap();
    assert_eq!(fs::read(dl.join("clip.mp4")).unwrap(), b"clip.mp4");
    assert_eq!(fs::read(dir.join("Videos").join("clip.mp4")).unwrap(), b"already here");

    // A file that took the name of a listed one is left alone.
    let shot = item(&y, "shot.PNG");
    fs::write(dl.join("shot.PNG"), b"another picture with the same name").unwrap();
    assert!(y.keep(&shot).is_err());
    assert!(y.bin(&shot).is_err());
    assert!(dl.join("shot.PNG").exists());

    #[cfg(windows)]
    for name in ["old.zip", "a folder"] {
        let binned = item(&y, name);
        y.bin(&binned).unwrap();
        assert!(!dl.join(name).exists(), "{name} went to the Recycle Bin");
        let mv = y.history[0].clone();
        y.undo(&mv).unwrap();
        assert!(dl.join(name).exists(), "{name} came back out");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Writes a file that looks `age` seconds old.
fn drop_file(dir: &Path, name: &str, text: &str, age: u64) -> PathBuf {
    let path = dir.join("dl").join(name);
    fs::write(&path, text).unwrap();
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
    path
}

fn extra_copies(y: &mut Yard) -> Vec<String> {
    let short = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
    let mut out: Vec<String> = y
        .scan(later())
        .proposals
        .iter()
        .filter_map(|p| p.same.as_ref().map(|s| format!("{}={}", short(&p.file), short(s))))
        .collect();
    out.sort();
    out
}

#[test]
fn only_true_copies_are_offered_and_one_always_stays() {
    let dir = scratch("same");
    drop_file(&dir, "report.bin", "same bytes", 100);
    std::thread::sleep(Duration::from_millis(1100)); // the next one arrives later
    let copy = drop_file(&dir, "report (1).bin", "same bytes", 50);
    drop_file(&dir, "lookalike.bin", "same size!", 40);
    drop_file(&dir, "empty.bin", "", 40);
    drop_file(&dir, "empty (1).bin", "", 40);
    drop_file(&dir, "half.crdownload", "same bytes", 40);

    let mut y = yard(&dir);
    assert_eq!(extra_copies(&mut y), ["report (1).bin=report.bin"]);
    assert_eq!(extra_copies(&mut yard(&dir)), ["report (1).bin=report.bin"], "the same answer from the saved record");

    // Nothing is binned once the file that should stay has changed or gone.
    let offer = y.scan(later()).proposals.into_iter().find(|p| p.same.is_some()).unwrap();
    let first = drop_file(&dir, "report.bin", "changed!!!", 10);
    assert!(y.accept(&offer).is_err());
    fs::remove_file(&first).unwrap();
    assert!(y.accept(&offer).is_err());
    assert!(copy.exists());
    assert!(extra_copies(&mut y).is_empty(), "the last copy is never offered");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_second_download_of_a_filed_document_is_recognised() {
    let dir = scratch("again");
    drop_file(&dir, "notes.txt", "my notes", 40);
    let mut y = yard(&dir);
    let item = y.others(&[]).into_iter().next().unwrap();
    let kept = PathBuf::from(y.keep(&item).unwrap());
    drop_file(&dir, "notes.txt", "my notes", 20);
    let offer = y.scan(later()).proposals.into_iter().next().unwrap();
    assert_eq!(offer.same.as_deref(), Some(kept.as_path()));

    y.skip(&offer);
    assert!(y.scan(later()).proposals.is_empty(), "a skipped copy is not offered again");

    // On Windows, through the real Recycle Bin and back.
    #[cfg(windows)]
    {
        y.accept(&offer).unwrap();
        assert!(!offer.file.exists());
        let mv = y.history[0].clone();
        assert!(mv.trashed);
        y.undo(&mv).unwrap();
        assert!(offer.file.exists());
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn offers_from_an_older_version_still_load() {
    let old = r#"{"file":"a.pdf","key":"k","app":"Zoom","name":null,"folder":null}"#;
    assert_eq!(serde_json::from_str::<Proposal>(old).unwrap().app.as_deref(), Some("Zoom"));
}

#[test]
fn copies_are_not_compared_past_the_time_limit() {
    let dir = scratch("slow");
    let files: Vec<_> = ["a.bin", "b.bin"]
        .iter()
        .map(|name| {
            let path = drop_file(&dir, name, "same bytes", 30);
            shipyard::same::File { key: shipyard::yard::key_for(&path).unwrap(), path, size: 10, arrived: SystemTime::now(), filed: false }
        })
        .collect();
    let mut digests = Default::default();
    assert!(shipyard::same::extras(files.clone(), &mut digests, Duration::ZERO).is_empty());
    assert_eq!(shipyard::same::extras(files, &mut digests, shipyard::same::PATIENCE).len(), 1, "found on the next scan");
    fs::remove_dir_all(&dir).unwrap();
}

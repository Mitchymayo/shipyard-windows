//! Names and files documents from their text, and matches installers to installed apps.
//! No file access here, so all of it is checked by `cargo test`.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// What Shipyard would call a document and where it would put it. `folder` is a folder
/// name inside Documents; `None` means rename in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Naming {
    pub name: String,
    pub folder: Option<String>,
    pub year: i32,
}

/// A calendar day: year, month, day.
pub type Day = (i32, u32, u32);

/// Kinds in order of preference when two score the same: the name, the Documents folder
/// it belongs in, and the phrases that mark it.
const KINDS: &[(&str, &str, &[&str])] = &[
    ("Credit Report", "Finances", &["credit report", "credit file", "credit score"]),
    ("Pay Stub", "Finances", &["pay stub", "earnings statement", "net pay", "pay period"]),
    ("Tax Form", "Finances", &["wage and tax statement", "form w-2", "form 1099", "form 1098", "form 1040"]),
    ("Invoice", "Receipts and Invoices", &["invoice"]),
    ("Receipt", "Receipts and Invoices", &["receipt", "order confirmation", "payment received"]),
    ("Statement", "Finances", &["statement period", "account statement", "statement date", "billing statement", "statement balance"]),
    ("Handbook", "Manuals", &["handbook"]),
    ("Manual", "Manuals", &["user manual", "owner's manual", "user guide", "instruction manual"]),
    ("Lease", "Contracts", &["lease agreement", "rental agreement"]),
    ("Resume", "Resumes", &["curriculum vitae", "professional summary", "work experience"]),
];

/// Senders worth putting in a file name, with the short form to use.
const SENDERS: &[(&str, &str)] = &[
    ("experian", "Experian"), ("equifax", "Equifax"), ("transunion", "TransUnion"),
    ("department of veterans affairs", "VA"), ("internal revenue service", "IRS"),
    ("capital one", "Capital One"), ("wells fargo", "Wells Fargo"), ("bank of america", "Bank of America"),
    ("navy federal", "Navy Federal"), ("usaa", "USAA"), ("american express", "American Express"),
    ("jpmorgan chase", "Chase"), ("discover bank", "Discover"), ("paypal", "PayPal"),
    ("progressive insurance", "Progressive"), ("geico", "GEICO"), ("state farm", "State Farm"),
    ("verizon", "Verizon"), ("t-mobile", "T-Mobile"), ("at&t", "AT&T"), ("cox communications", "Cox"),
    ("amazon", "Amazon"), ("walmart", "Walmart"), ("best buy", "Best Buy"), ("home depot", "Home Depot"),
    ("costco", "Costco"), ("fiverr", "Fiverr"), ("vercel", "Vercel"), ("anthropic", "Anthropic"),
    ("github", "GitHub"), ("spotify", "Spotify"), ("netflix", "Netflix"), ("adobe", "Adobe"),
];

/// Words that say nothing about which document this is.
const FILLER: &[&str] = &[
    "invoice", "receipt", "statement", "report", "creditreport", "credit", "document", "doc", "scan", "scanned",
    "file", "download", "untitled", "img", "image", "photo", "screenshot", "copy", "final", "new", "pdf", "form",
    "attachment", "export", "output", "print", "page", "annual", "the", "of", "my",
];

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// The kinds of file that have a folder of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Video,
    Audio,
    Picture,
    Document,
}

/// The kind of a file, from its extension. `None` when it has no clear home, such as archives,
/// installers and code.
pub fn file_kind(file_name: &str) -> Option<Kind> {
    let ext = split_ext(file_name).1.to_lowercase();
    match ext.as_str() {
        "mp4" | "m4v" | "mov" | "mkv" | "avi" | "wmv" | "webm" | "mpg" | "mpeg" | "flv" | "3gp" => Some(Kind::Video),
        "mp3" | "m4a" | "wav" | "flac" | "aac" | "ogg" | "opus" | "wma" | "aif" | "aiff" => Some(Kind::Audio),
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "bmp" | "tif" | "tiff" | "svg" | "avif" => Some(Kind::Picture),
        "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "csv" | "xls" | "xlsx" | "ods" | "ppt" | "pptx" | "odp" | "epub" => {
            Some(Kind::Document)
        }
        _ => None,
    }
}

/// Splits "name.ext" into ("name", "ext"). A leading dot is part of the name.
pub fn split_ext(file_name: &str) -> (&str, &str) {
    match file_name.rfind('.') {
        Some(i) if i > 0 && i + 1 < file_name.len() => (&file_name[..i], &file_name[i + 1..]),
        _ => (file_name, ""),
    }
}

/// "creditReport_6348568622" becomes ["credit", "report", "6348568622"].
pub fn words(stem: &str) -> Vec<String> {
    let mut spaced = String::new();
    let mut previous = ' ';
    for c in stem.chars() {
        if (c.is_uppercase() && previous.is_lowercase()) || (c.is_numeric() != previous.is_numeric()) {
            spaced.push(' ');
        }
        spaced.push(if c.is_alphanumeric() { c } else { ' ' });
        previous = c;
    }
    spaced.to_lowercase().split_whitespace().map(String::from).collect()
}

/// True when the name alone would not tell two such files apart.
pub fn is_vague(stem: &str) -> bool {
    !words(stem)
        .iter()
        .any(|w| w.chars().count() >= 3 && w.chars().any(char::is_alphabetic) && !FILLER.contains(&w.as_str()))
}

fn prefix(text: &str, chars: usize) -> &str {
    match text.char_indices().nth(chars) {
        Some((i, _)) => &text[..i],
        None => text,
    }
}

/// How often the phrase starts a word in the text, so "invoice" is not counted inside
/// another word.
fn count(phrase: &str, text: &str) -> usize {
    text.match_indices(phrase)
        .filter(|(at, _)| !text[..*at].chars().next_back().is_some_and(char::is_alphabetic))
        .count()
}

fn kind(text: &str, stem: &str) -> Option<(&'static str, &'static str)> {
    let name = words(stem).join(" ");
    let top = prefix(text, 500);
    let mut best: Option<(usize, &str, &str)> = None;
    for (kind, folder, phrases) in KINDS {
        let mut score = 0;
        for p in *phrases {
            score += count(p, text);
            if name.contains(p) {
                score += 3;
            }
        }
        // One passing mention is not enough: a contract that says "invoice" once is not an
        // invoice. The words have to be near the top, repeated, or in the name.
        if score < 2 && !phrases.iter().any(|p| top.contains(p)) {
            continue;
        }
        if score > best.map_or(0, |b| b.0) {
            best = Some((score, kind, folder));
        }
    }
    best.map(|b| (b.1, b.2))
}

/// Only the top of the first page counts, where a letterhead is: the first 300 characters.
/// Further down, a bank statement names every shop its owner paid.
fn sender(text: &str) -> Option<&'static str> {
    let head = prefix(text, 300);
    let mut best: Option<(usize, &str)> = None;
    for (phrase, short) in SENDERS {
        let n = count(phrase, head);
        if n > best.map_or(0, |b| b.0) {
            best = Some((n, short));
        }
    }
    best.map(|b| b.1)
}

fn patterns() -> &'static [Regex; 5] {
    static P: OnceLock<[Regex; 5]> = OnceLock::new();
    P.get_or_init(|| {
        let m = "jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?";
        // [0-9], not \d: \d also matches digits from other scripts, which cannot be read as numbers.
        [
            Regex::new(r"\b([0-9]{4})-([0-9]{2})-([0-9]{2})\b").unwrap(),
            Regex::new(r"\b([0-9]{1,2})/([0-9]{1,2})/([0-9]{4})\b").unwrap(),
            Regex::new(&format!(r"\b({m})\.?\s+([0-9]{{1,2}})(?:st|nd|rd|th)?,?\s+([0-9]{{4}})\b")).unwrap(),
            Regex::new(&format!(r"\b([0-9]{{1,2}})\s+({m})\.?,?\s+([0-9]{{4}})\b")).unwrap(),
            Regex::new(r"\b(date|dated|issued|generated|printed)\b").unwrap(),
        ]
    })
}

fn month(name: &str) -> Option<u32> {
    MONTHS.iter().position(|m| name.starts_with(m)).map(|i| i as u32 + 1)
}

/// The document's own date: one that follows a label such as "Invoice date" wins, then the
/// first date in the text. Birth dates and due dates are passed over. `text` is lower case.
pub fn date(text: &str, latest: Day) -> Option<Day> {
    let p = patterns();
    // A document cannot be dated after the day it was saved (a week of slack for clocks and
    // time zones), which rules out "next bill" and renewal dates.
    let limit = latest.0 as i64 * 372 + latest.1 as i64 * 31 + latest.2 as i64 + 7;
    let mut found: Vec<(usize, Day, bool)> = Vec::new();
    for (i, re) in p[..4].iter().enumerate() {
        for c in re.captures_iter(text) {
            let n = |g: usize| c[g].parse::<u32>().ok();
            let day = match i {
                0 => (n(1), n(2), n(3)),
                1 => (n(3), n(1), n(2)),
                2 => (n(3), month(&c[1]), n(2)),
                _ => (n(3), month(&c[2]), n(1)),
            };
            let (Some(y), Some(m), Some(d)) = day else { continue };
            if y < 2000 || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
                continue;
            }
            if y as i64 * 372 + m as i64 * 31 + d as i64 > limit {
                continue;
            }
            let at = c.get(0).unwrap().start();
            let before: Vec<char> = text[..at].chars().rev().take(28).collect();
            let lead: String = before.into_iter().rev().collect();
            if ["birth", "dob", "due", "expir", "next", "renew", "valid"].iter().any(|w| lead.contains(w)) {
                continue;
            }
            found.push((at, (y as i32, m, d), p[4].is_match(&lead)));
        }
    }
    found.sort_by_key(|f| f.0);
    found.iter().find(|f| f.2).or(found.first()).map(|f| f.1)
}

/// The first line that reads like a title, for documents with no known kind or sender.
fn title(original: &str) -> Option<String> {
    for line in original.split(['\n', '\r']).filter(|l| !l.is_empty()).take(8) {
        let worded = line.split(' ').filter(|w| w.chars().any(char::is_alphabetic)).count();
        if !(2..=8).contains(&worded) || line.chars().count() > 60 {
            continue;
        }
        let clean: String = line.chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '&')).collect();
        return Some(clean.split(' ').filter(|w| !w.is_empty()).take(6).collect::<Vec<_>>().join(" "));
    }
    None
}

/// The name and folder for a document, or `None` to leave it alone. `text` is what was read
/// from the file. `file_date` is used when the text has no date of its own.
pub fn propose(file_name: &str, text: Option<&str>, file_date: Day) -> Option<Naming> {
    let (stem, ext) = split_ext(file_name);
    let original = prefix(text.unwrap_or(""), 6000);
    let lower = original.to_lowercase();
    let kind = kind(&lower, stem);
    let day = date(&lower, file_date).unwrap_or(file_date);

    let mut label = if is_vague(stem) {
        let parts: Vec<&str> = [sender(&lower), kind.map(|k| k.0)].into_iter().flatten().collect();
        if parts.is_empty() {
            // A title is only trusted from a document. The first words in a picture are
            // usually whatever was on screen.
            if !ext.eq_ignore_ascii_case("pdf") {
                return None;
            }
            title(original)?
        } else {
            parts.join(" ")
        }
    } else {
        // A clear name is kept. Without a known kind there is nowhere better to put it.
        kind?;
        static STAMP: OnceLock<Regex> = OnceLock::new();
        let stamp = STAMP.get_or_init(|| Regex::new(r"^\d{4}-\d{2}-\d{2} ").unwrap());
        stamp.replace(stem, "").into_owned()
    };
    // Characters Windows does not allow in a file name.
    label = label.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-");
    let label = label.trim().trim_end_matches('.');
    if label.is_empty() {
        return None;
    }
    let dot = if ext.is_empty() { String::new() } else { format!(".{ext}") };
    Some(Naming {
        name: format!("{:04}-{:02}-{:02} {label}{dot}", day.0, day.1, day.2),
        folder: kind.map(|k| k.1.to_string()),
        year: day.0,
    })
}

/// Lower case letters and digits only, so "OBS Studio" and "obs-studio" compare equal.
pub fn app_key(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The installed app this installer is for, by name. The app's name has to be the first
/// word or words of the file name: "OBS-Studio-31.0-Windows-Installer.exe" is OBS Studio,
/// but "jobs-list.exe" is not OBS.
pub fn installed_app<'a>(file_name: &str, apps: impl IntoIterator<Item = &'a String>) -> Option<&'a String> {
    let (stem, ext) = split_ext(file_name);
    if !["exe", "msi", "msix", "dmg", "pkg"].contains(&ext.to_lowercase().as_str()) {
        return None;
    }
    let mut starts = Vec::new();
    let mut joined = String::new();
    for w in words(stem).iter().take(4) {
        joined.push_str(w);
        starts.push(joined.clone());
    }
    let mut best: Option<&String> = None;
    for app in apps {
        let k = app_key(app);
        if k.chars().count() < 3 || !starts.contains(&k) {
            continue;
        }
        if k.len() > best.map_or(0, |b| app_key(b).len()) {
            best = Some(app);
        }
    }
    best
}

/// "7-Zip 24.08 (x64)" becomes "7-Zip": the name an installer file would start with.
pub fn app_name(display_name: &str) -> String {
    static TAIL: OnceLock<Regex> = OnceLock::new();
    let tail = TAIL.get_or_init(|| Regex::new(r"(\s*\([^)]*\)|\s+v?[0-9][0-9.]*|\s+(x64|x86|64-bit|32-bit))+\s*$").unwrap());
    tail.replace(display_name.trim(), "").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: Day = (2026, 12, 14);
    const INVOICE: &str = "ACME TOOLS\nInvoice\nInvoice date: March 3, 2026\nDue date: 04/02/2026\nSold by Amazon Services\nTotal $41.20\nAmazon order 1";
    const REPORT: &str = "Experian\nYour credit report\nDate of birth: 01/02/1990\nReport date 12/14/2026\nExperian credit file";

    fn naming(name: &str, folder: Option<&str>) -> Option<Naming> {
        Some(Naming { name: name.into(), folder: folder.map(String::from), year: 2026 })
    }

    #[test]
    fn vague_names() {
        for vague in ["Invoice", "creditReport_6348568622", "CreditReport", "screenshot-2026-12-05-140715"] {
            assert!(is_vague(vague), "{vague}");
        }
        assert!(!is_vague("Annual Credit Report - Experian"));
        assert!(!is_vague("employee hand book"));
    }

    #[test]
    fn documents() {
        assert_eq!(propose("Invoice.pdf", Some(INVOICE), TODAY), naming("2026-03-03 Amazon Invoice.pdf", Some("Receipts and Invoices")));
        assert_eq!(propose("creditReport_6348568622.pdf", Some(REPORT), TODAY), naming("2026-12-14 Experian Credit Report.pdf", Some("Finances")));
        assert_eq!(
            propose("Annual Credit Report - Experian.pdf", Some(REPORT), TODAY),
            naming("2026-12-14 Annual Credit Report - Experian.pdf", Some("Finances"))
        );
        assert_eq!(
            propose("employee hand book.pdf", Some("Employee Handbook\nWelcome to the team. This handbook explains"), TODAY),
            naming("2026-12-14 employee hand book.pdf", Some("Manuals"))
        );
        assert_eq!(
            propose("scan0004.pdf", Some("Garden Club Spring Newsletter\nHello members, planting starts soon."), TODAY),
            naming("2026-12-14 Garden Club Spring Newsletter.pdf", None)
        );
        assert_eq!(propose("2026-03-03 Amazon Invoice.pdf", Some(INVOICE), TODAY).unwrap().name, "2026-03-03 Amazon Invoice.pdf");
    }

    #[test]
    fn left_alone() {
        assert_eq!(propose("screenshot-2026-12-05-140715.png", Some(""), TODAY), None);
        assert_eq!(propose("screenshot-2026-12-05-140715.png", Some("Filter by name\nSome app window text here"), TODAY), None);
        assert_eq!(propose("holiday plans.pdf", Some("Some notes about a trip in 2027"), TODAY), None);
        let agreement = "This services agreement sets out the terms between the parties. ".repeat(12) + "The supplier will send an invoice each month.";
        assert_eq!(propose("agreement.pdf", Some(&agreement), TODAY), None);
    }

    #[test]
    fn dates() {
        assert_eq!(date("statement date: 2026-11-30 payment due 12/25/2026", TODAY).unwrap().2, 30);
        assert_eq!(date("printed 5 november 2026", TODAY).unwrap().1, 11);
        assert_eq!(date("copyright 1987", TODAY), None);
        assert_eq!(date("your next bill is on 01/14/2027. invoice date 12/01/2026", TODAY).unwrap().1, 12);
        assert_eq!(date("last update 03/04/2026 invoice date: 05/06/2026", TODAY).unwrap().1, 5);
        assert_eq!(date("dated \u{0662}\u{0660}\u{0662}\u{0666}-01-02", TODAY), None);
    }

    #[test]
    fn sender_is_the_letterhead() {
        let statement = "Harbor Credit Union\n100 Harbor Street, Suite 4, Springfield\nMember services 555-0100\nAccount statement\nStatement date: 11/30/2026\nPrimary savings and checking summary for the period\nOpening balance 1,200.00  Deposits 800.00  Withdrawals 480.00  Closing balance 1,520.00\nTransactions this period, listed by posting date\n".to_string()
            + &"Card purchase AMAZON MKTPLACE 12.00\n".repeat(40);
        assert_eq!(propose("statement.pdf", Some(&statement), TODAY).unwrap().name, "2026-11-30 Statement.pdf");
    }

    #[test]
    fn names_are_legal_on_windows() {
        let n = propose("scan1.pdf", Some("Budget: Q3 / Q4 plan?\nbody text follows here"), TODAY).unwrap();
        assert!(!n.name.contains([':', '/', '?']), "{}", n.name);
    }

    #[test]
    fn installers() {
        let apps: Vec<String> = ["Bambu Studio", "PdfCraft", "OBS Studio", "Notes", "Blender", "7-Zip"].iter().map(|s| s.to_string()).collect();
        let hit = |f: &str| installed_app(f, &apps).map(String::as_str);
        assert_eq!(hit("Bambu_Studio_win_public-v02.09.02.62.exe"), Some("Bambu Studio"));
        assert_eq!(hit("pdfcraft-0.23.2-windows-x64.msi"), Some("PdfCraft"));
        assert_eq!(hit("OBS-Studio-31.0.3-Windows-Installer.exe"), Some("OBS Studio"));
        assert_eq!(hit("blender-4.5.1-windows-x64.msi"), Some("Blender"));
        assert_eq!(hit("SomethingElse-1.0.exe"), None);
        assert_eq!(hit("my notes.pdf"), None);
        assert_eq!(hit("jobs-list.exe"), None);
        assert_eq!(hit("my-blender-addons.msi"), None);
    }

    #[test]
    fn display_names() {
        assert_eq!(app_name("7-Zip 24.08 (x64)"), "7-Zip");
        assert_eq!(app_name("Mozilla Firefox (x64 en-US)"), "Mozilla Firefox");
        assert_eq!(app_name("OBS Studio"), "OBS Studio");
        assert_eq!(app_name("Blender 4.5"), "Blender");
    }
}

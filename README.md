# Shipyard for Windows

A small Windows tray app that keeps the Downloads folder in order. It reads each new PDF on your PC, offers a clear name and a folder for it, and offers to move an installer to the Recycle Bin once its program is installed. Nothing moves until you say so, and every move can be undone.

This is the Windows version of [Shipyard for Mac](https://github.com/Mitchymayo/shipyard). It is written in Rust and is one `.exe` with no installer.

## What it does

- **Documents:** a PDF called `Invoice.pdf` is read, and Shipyard offers `2026-03-03 Amazon Invoice.pdf` in `Documents\Receipts and Invoices\2026`. The date and sender come from the document's own text. A file with a clear name keeps it and gets the date in front.
- **Installers:** an `.exe`, `.msi` or `.msix` whose program is already in Windows' list of installed apps, and was installed after the file arrived, gets an offer to move it to the Recycle Bin.
- **Extra copies:** a file with exactly the same contents as another one says `Same as report.pdf` and gets an offer to move it to the Recycle Bin. Shipyard compares what is inside, never just the name. The file that arrived first stays, and so does one it has already filed.
- **One click each:** right-click the box icon in the tray. Each file has Rename and Move, Move to Recycle Bin, Skip and Show in File Explorer. A skipped file is not offered again unless it changes.
- **Everything else:** the five newest files and folders it has no offer for are listed too, each with one click to keep it, move it to the Recycle Bin or show it in File Explorer. Keep moves it by kind, to your Videos, Pictures, Music or Documents folder. Archives, installers, code and folders have no Keep item. If there are more, one item opens Downloads.
- **Undo:** the last ten moves are in the menu. Undo puts the file back under its old name, including out of the Recycle Bin. A move leaves the list once its file is gone for good, for example after the Recycle Bin is emptied.
- **Empty Recycle Bin:** one item in the menu empties the Recycle Bin. Windows asks first, because that cannot be undone.
- **Badge on the icon:** a small number on the box icon is how many items are in Downloads, so a growing pile is hard to miss. Hover for the count of files waiting to be sorted.

Files it has no good offer for are listed without a suggestion and otherwise left alone: videos, archives, pictures, and documents with a clear name and no known kind.

## Differences from the Mac version

- It reads PDFs that contain text. Scanned PDFs and pictures are not read, because this version has no text recognition yet.
- The menu is a standard Windows tray menu, not a glass panel.

## Privacy

Everything is read on this PC. Nothing is sent anywhere. The text of a file is never saved or logged; only the proposed name is kept, so a file is read once. When a PDF has no known sender or kind, its first line (up to six words) becomes the proposed name, so those few words are kept too. To spot extra copies it keeps a fingerprint (SHA-256) of files that are the same size, never their contents.

## Get it

Download `shipyard.exe` from [Releases](https://github.com/Mitchymayo/shipyard-windows/releases) and run it. The file is not signed, so Windows may show a warning the first time: choose **More info**, then **Run anyway**. [More about the first run](FIRST-RUN.md). Turn on **Launch at Login** in the menu to start it with Windows.

## Build it yourself

Needs [Rust](https://rustup.rs) on Windows 10 or 11.

```
cargo test
cargo build --release
target\release\shipyard.exe
```

## How it is put together

| File | Job |
|---|---|
| `src/rules.rs` | Names and files a document from its text, and matches installers to programs. No file access, so `cargo test` checks all of it. |
| `src/same.rs` | Finds files with exactly the same contents. |
| `src/extract.rs` | Reads text from PDFs. |
| `src/yard.rs` | Scans Downloads, moves files, keeps the undo list. |
| `src/platform.rs` | The Windows parts: installed programs, Recycle Bin, launch at login. |
| `src/main.rs` | The tray icon and menu, and the command line flags below. |

The tray app runs a copy of itself (`--scan-json`) for each scan. That helper reads the files and exits, so a damaged PDF cannot take the tray app down.

## Trying it without touching real files

```
shipyard.exe --scan
shipyard.exe --downloads C:\tmp\dl --documents C:\tmp\docs --apps C:\tmp\apps --state C:\tmp\state.json --accept-all
shipyard.exe --downloads C:\tmp\dl --documents C:\tmp\docs --apps C:\tmp\apps --state C:\tmp\state.json --undo-all
```

`--scan` prints the offers for the real Downloads and changes nothing. `--accept-all` and `--undo-all` refuse to run unless `--downloads`, `--documents` and `--state` are all given, so they can never act on the real Downloads by accident. With `--apps`, the folders inside that folder stand in for installed programs.

## Status

A personal project, shared as is. GitHub Actions builds it on Windows on every change and clicks through its menu with a real mouse (`verify/drive.py`). The kinds of document and the list of senders it knows are short lists at the top of `src/rules.rs`.

## License

MIT. See `LICENSE`.

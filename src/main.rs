// No console window when started from the Start menu or at login.
#![cfg_attr(windows, windows_subsystem = "windows")]

// `shipyard --scan-json` is the helper the tray app runs for each scan: it reads the files,
// prints its offers as JSON and exits, so a PDF that crashes or hangs the reader cannot
// take the tray app with it.
// `shipyard --scan` prints what it would offer and changes nothing. The other flags point
// it at scratch folders so accepting and undoing can be tried safely:
//   --downloads <dir> --documents <dir> --apps <dir> --state <file> [--scan | --accept-all | --undo-all]

use shipyard::platform;
use shipyard::yard::{Found, Item, Move, Proposal, Yard, is_hidden};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

const MARK: &str = "SHIPYARD-JSON ";
/// How many files without an offer the menu lists, the same as on the Mac.
const OTHERS: usize = 5;
const FOLDER_FLAGS: [&str; 4] = ["--downloads", "--documents", "--apps", "--state"];

fn option(args: &[String], name: &str) -> Option<String> {
    let at = args.iter().position(|a| a == name)?;
    args.get(at + 1).filter(|v| !v.starts_with("--")).cloned()
}

fn describe(p: &Proposal) -> String {
    let name = p.file.file_name().unwrap_or_default().to_string_lossy();
    if let Some(same) = &p.same {
        return format!("BIN    {name}  (same as {})", same.file_name().unwrap_or_default().to_string_lossy());
    }
    match &p.app {
        Some(app) => format!("BIN    {name}  ({app} is installed)"),
        None => {
            let folder = p.folder.as_ref().map(|f| format!("{}{}", f.display(), std::path::MAIN_SEPARATOR)).unwrap_or_default();
            format!("MOVE   {name}  ->  {folder}{}", p.name.as_deref().unwrap_or(""))
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let mut yard = Yard::new(
        option(&args, "--downloads").map(PathBuf::from).unwrap_or_else(platform::downloads),
        option(&args, "--documents").map(PathBuf::from).unwrap_or_else(platform::documents),
        option(&args, "--apps").map(PathBuf::from),
        option(&args, "--state").map(PathBuf::from).unwrap_or_else(platform::state_file),
    );

    // The real Videos, Pictures and Music are only used along with the real Documents.
    if option(&args, "--documents").is_none() {
        yard.media = None;
    }

    if has("--scan-json") {
        let found = yard.scan(SystemTime::now());
        println!("\n{MARK}{}", serde_json::to_string(&found).unwrap_or_default());
        return;
    }

    if has("--scan") || has("--accept-all") || has("--undo-all") {
        platform::attach_console();
        // The flags that change files only work on folders named on the command line, never
        // on the real Downloads and Documents by default.
        let changes = has("--accept-all") || has("--undo-all");
        if changes && ["--downloads", "--documents", "--state"].iter().any(|f| option(&args, f).is_none()) {
            println!("--accept-all and --undo-all need --downloads, --documents and --state.");
            std::process::exit(2);
        }
        // Pretend the clock is a little ahead so files written a moment ago count as finished.
        let found = yard.scan(SystemTime::now() + Duration::from_secs(10)).proposals;
        if has("--undo-all") {
            for mv in yard.history.clone() {
                match yard.undo(&mv) {
                    Ok(back) => println!("UNDONE {}  ->  {back}", mv.to),
                    Err(e) => println!("FAILED {e}"),
                }
            }
        } else {
            for p in &found {
                println!("{}", describe(p));
                if has("--accept-all") {
                    match yard.accept(p) {
                        Ok(to) => println!("  done: {to}"),
                        Err(e) => println!("  FAILED {e}"),
                    }
                }
            }
            if found.is_empty() {
                println!("Nothing to sort.");
            }
        }
        return;
    }

    // One tray icon per user, unless this copy was pointed at its own scratch folders.
    if option(&args, "--state").is_none() && !platform::single_instance() {
        return;
    }
    run_tray(yard, args);
}

enum UserEvent {
    Menu(String),
    Changed,
    Scanned(Option<Found>),
}

enum Action {
    Accept(Proposal),
    Skip(Proposal),
    Reveal(PathBuf),
    Keep(Item),
    Bin(Item),
    OpenDownloads,
    Undo(Move),
    ScanNow,
    EmptyBin,
    ToggleLogin,
    Quit,
}

/// Runs this same program as a helper that reads the files and exits. `None` when the
/// helper crashed, hung or printed something unreadable.
fn scan_in_helper(args: &[String]) -> Option<Found> {
    let mut command = Command::new(std::env::current_exe().ok()?);
    command.arg("--scan-json").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    for flag in FOLDER_FLAGS {
        if let Some(value) = option(args, flag) {
            command.arg(flag).arg(value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = String::new();
        let _ = stdout.read_to_string(&mut out);
        out
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > Duration::from_secs(90) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return None,
        }
    }
    let out = reader.join().ok()?;
    let line = out.lines().rev().find(|l| l.starts_with(MARK))?;
    serde_json::from_str(&line[MARK.len()..]).ok()
}

/// Digits 0 to 9, three dots wide and five tall, one row per number, top row first.
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7], [2, 6, 2, 2, 7], [7, 1, 7, 4, 7], [7, 1, 7, 1, 7], [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7], [7, 4, 7, 5, 7], [7, 1, 1, 1, 1], [7, 5, 7, 5, 7], [7, 5, 7, 1, 7],
];

/// A box, drawn here so the program needs no picture file. A badge on its top right corner
/// shows how many items are in Downloads (99 stands for 99 or more).
fn icon(count: usize) -> Icon {
    const N: i32 = 32;
    let mut px = vec![0u8; (N * N * 4) as usize];
    let mut set = |x: i32, y: i32, c: [u8; 4]| {
        if (0..N).contains(&x) && (0..N).contains(&y) {
            px[((y * N + x) * 4) as usize..][..4].copy_from_slice(&c);
        }
    };
    let (dark, light) = ([28, 28, 30, 255], [246, 246, 246, 255]);
    for y in 7..29 {
        for x in 3..29 {
            let edge = x < 5 || x > 26 || y < 9 || y > 26;
            let lid = (14..16).contains(&y);
            let tape = (14..18).contains(&x) && y < 14;
            set(x, y, if edge || lid || tape { dark } else { light });
        }
    }
    if count > 0 {
        let digits: Vec<usize> = count.min(99).to_string().bytes().map(|b| (b - b'0') as usize).collect();
        // Each dot of a digit is drawn three by three, so the number survives being shrunk.
        let width = digits.len() as i32 * 9 + (digits.len() as i32 - 1) * 2 + 6;
        let left = N - width;
        for y in 0..19 {
            for x in left..N {
                let edge = x == left || x == N - 1 || y == 0 || y == 18;
                set(x, y, if edge { light } else { dark });
            }
        }
        for (i, d) in digits.iter().enumerate() {
            for (row, bits) in DIGITS[*d].iter().enumerate() {
                for col in 0..3 {
                    if bits & (4 >> col) != 0 {
                        for dy in 0..3 {
                            for dx in 0..3 {
                                set(left + 3 + i as i32 * 11 + col * 3 + dx, 2 + row as i32 * 3 + dy, light);
                            }
                        }
                    }
                }
            }
        }
    }
    Icon::from_rgba(px, N as u32, N as u32).expect("a 32 by 32 picture")
}

struct App {
    yard: Yard,
    args: Vec<String>,
    proposals: Vec<Proposal>,
    actions: Vec<Action>,
    scanning: bool,
    scan_again: bool,
    scan_failed: bool,
}

impl App {
    fn add(&mut self, action: Action) -> String {
        self.actions.push(action);
        format!("a{}", self.actions.len() - 1)
    }

    /// The whole menu, built fresh after every scan and every click.
    fn menu(&mut self) -> Menu {
        self.actions.clear();
        self.yard.prune_history();
        let menu = Menu::new();
        let note = |text: &str| MenuItem::new(text, false, None);
        let count = self.proposals.len();
        let items = self.items_in_downloads();
        let in_folder = if items == 1 { "1 item in Downloads".to_string() } else { format!("{items} items in Downloads") };
        let head = if count == 0 { in_folder } else { format!("{in_folder}, {count} to sort") };
        let _ = menu.append(&note(&head));
        if !self.yard.downloads.is_dir() {
            let _ = menu.append(&note("Shipyard cannot see the Downloads folder."));
        }
        if self.scan_failed {
            let _ = menu.append(&note("The last scan did not finish."));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());

        for p in self.proposals.clone().into_iter().take(12) {
            let name = p.file.file_name().unwrap_or_default().to_string_lossy().replace('&', "&&");
            let sub = Submenu::new(&name, true);
            let yes = if let Some(app) = &p.app {
                let _ = sub.append(&note(&format!("{app} is already installed")));
                "Move to Recycle Bin"
            } else if let Some(same) = &p.same {
                let first = same.file_name().unwrap_or_default().to_string_lossy().replace('&', "&&");
                let _ = sub.append(&note(&format!("Same as {first}")));
                if let Some(home) = same.parent().filter(|h| *h != self.yard.downloads) {
                    let _ = sub.append(&note(&format!("Kept in: {}", home.display().to_string().replace('&', "&&"))));
                }
                "Move to Recycle Bin"
            } else {
                let _ = sub.append(&note(&format!("Rename to: {}", p.name.as_deref().unwrap_or("").replace('&', "&&"))));
                match &p.folder {
                    Some(folder) => {
                        let _ = sub.append(&note(&format!("Move to: {}", folder.display())));
                        "Rename and Move"
                    }
                    None => "Rename",
                }
            };
            let _ = sub.append(&PredefinedMenuItem::separator());
            let _ = sub.append(&MenuItem::with_id(self.add(Action::Accept(p.clone())), yes, true, None));
            let _ = sub.append(&MenuItem::with_id(self.add(Action::Skip(p.clone())), "Skip", true, None));
            let _ = sub.append(&MenuItem::with_id(self.add(Action::Reveal(p.file.clone())), "Show in File Explorer", true, None));
            let _ = menu.append(&sub);
        }
        if count > 12 {
            let _ = menu.append(&note(&format!("and {} more", count - 12)));
        }
        if count > 0 {
            let _ = menu.append(&PredefinedMenuItem::separator());
        }

        // Everything else in the folder, so a file with no offer does not look overlooked.
        let others = self.yard.others(&self.proposals);
        if !others.is_empty() {
            if count > 0 {
                let _ = menu.append(&note("No suggestion"));
            }
            for item in others.iter().take(OTHERS) {
                let name = item.file.file_name().unwrap_or_default().to_string_lossy().replace('&', "&&");
                let sub = Submenu::new(&name, true);
                if let Some(folder) = self.yard.home(item) {
                    let label = format!("Keep in {}", folder.file_name().unwrap_or_default().to_string_lossy().replace('&', "&&"));
                    let _ = sub.append(&MenuItem::with_id(self.add(Action::Keep(item.clone())), label, true, None));
                }
                let _ = sub.append(&MenuItem::with_id(self.add(Action::Bin(item.clone())), "Move to Recycle Bin", true, None));
                let _ = sub.append(&MenuItem::with_id(self.add(Action::Reveal(item.file.clone())), "Show in File Explorer", true, None));
                let _ = menu.append(&sub);
            }
            if others.len() > OTHERS {
                let more = format!("and {} more in Downloads", others.len() - OTHERS);
                let _ = menu.append(&MenuItem::with_id(self.add(Action::OpenDownloads), more, true, None));
            }
            let _ = menu.append(&PredefinedMenuItem::separator());
        }

        if !self.yard.history.is_empty() {
            let _ = menu.append(&note("Recently sorted"));
            for mv in self.yard.history.clone().into_iter().take(10) {
                let shown = if mv.trashed { &mv.from } else { &mv.to };
                let name = PathBuf::from(shown).file_name().unwrap_or_default().to_string_lossy().replace('&', "&&");
                let _ = menu.append(&MenuItem::with_id(self.add(Action::Undo(mv.clone())), format!("Undo: {name}"), true, None));
            }
            let _ = menu.append(&PredefinedMenuItem::separator());
        }

        let _ = menu.append(&MenuItem::with_id(self.add(Action::ScanNow), "Scan Now", true, None));
        if platform::CAN_EMPTY_BIN {
            let _ = menu.append(&MenuItem::with_id(self.add(Action::EmptyBin), "Empty Recycle Bin...", true, None));
        }
        if let Some(on) = platform::launches_at_login() {
            let _ = menu.append(&CheckMenuItem::with_id(self.add(Action::ToggleLogin), "Launch at Login", true, on, None));
        }
        let _ = menu.append(&MenuItem::with_id(self.add(Action::Quit), "Quit Shipyard", true, None));
        menu
    }

    /// How many things are in Downloads right now: files and folders, not hidden ones.
    fn items_in_downloads(&self) -> usize {
        std::fs::read_dir(&self.yard.downloads)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| !is_hidden(&e.file_name().to_string_lossy()))
                    .count()
            })
            .unwrap_or(0)
    }

    fn refresh(&mut self, tray: &TrayIcon) {
        let count = self.proposals.len();
        let items = self.items_in_downloads();
        let _ = tray.set_icon(Some(icon(items)));
        let tip = format!("Shipyard: {items} in Downloads, {count} to sort");
        let _ = tray.set_tooltip(Some(tip));
        tray.set_menu(Some(Box::new(self.menu())));
    }
}

fn run_tray(yard: Yard, args: Vec<String>) {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = Mutex::new(event_loop.create_proxy());
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
        let _ = proxy.lock().unwrap().send_event(UserEvent::Menu(e.id.0.clone()));
    })));

    // Told when anything in Downloads changes. Kept alive for as long as the program runs.
    let proxy = Mutex::new(event_loop.create_proxy());
    let mut watcher = notify::recommended_watcher(move |_event| {
        let _ = proxy.lock().unwrap().send_event(UserEvent::Changed);
    })
    .ok();
    if let Some(w) = watcher.as_mut() {
        use notify::Watcher;
        let _ = w.watch(&yard.downloads, notify::RecursiveMode::NonRecursive);
    }

    let scan_proxy = event_loop.create_proxy();
    let mut app = App { yard, args, proposals: vec![], actions: vec![], scanning: false, scan_again: false, scan_failed: false };
    let mut tray: Option<TrayIcon> = None;
    // When to scan next: shortly after the folder goes quiet, and every ten minutes anyway
    // in case the watcher missed something or could not start.
    let mut due = Some(Instant::now());

    event_loop.run(move |event, _, control_flow| {
        let _keep = &watcher;
        match event {
            Event::NewEvents(StartCause::Init) => {
                let built = TrayIconBuilder::new().with_icon(icon(0)).with_tooltip("Shipyard").with_menu(Box::new(app.menu())).build();
                match built {
                    Ok(t) => tray = Some(t),
                    Err(e) => {
                        platform::alert(&format!("Shipyard could not add its icon: {e}"));
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                }
            }
            // Wait for the folder to go quiet, so a file is not read while a browser is still
            // writing or renaming it.
            Event::UserEvent(UserEvent::Changed) => due = Some(Instant::now() + Duration::from_secs(5)),
            Event::UserEvent(UserEvent::Scanned(result)) => {
                app.scanning = false;
                app.scan_failed = result.is_none();
                let settled = result.as_ref().map(|r| r.settled);
                // A scan that failed keeps the last good list, so a crash never reads as "tidy".
                if let Some(found) = result {
                    app.proposals = found.proposals;
                }
                if let Some(t) = &tray {
                    app.refresh(t);
                }
                due = if app.scan_again {
                    app.scan_again = false;
                    Some(Instant::now())
                } else if settled == Some(false) {
                    Some(Instant::now() + Duration::from_secs(5))
                } else {
                    Some(Instant::now() + Duration::from_secs(600))
                };
            }
            Event::UserEvent(UserEvent::Menu(id)) => {
                let index = id.strip_prefix('a').and_then(|n| n.parse::<usize>().ok());
                let Some(index) = index.filter(|i| *i < app.actions.len()) else { return };
                let mut failed = None;
                match app.actions.swap_remove(index) {
                    Action::Accept(p) => {
                        failed = app.yard.accept(&p).err();
                        app.proposals.retain(|q| q.key != p.key);
                    }
                    Action::Skip(p) => {
                        app.yard.skip(&p);
                        app.proposals.retain(|q| q.key != p.key);
                    }
                    Action::Reveal(file) => platform::reveal(&file),
                    Action::Keep(item) => failed = app.yard.keep(&item).err(),
                    Action::Bin(item) => failed = app.yard.bin(&item).err(),
                    Action::OpenDownloads => platform::open_folder(&app.yard.downloads),
                    Action::Undo(mv) => failed = app.yard.undo(&mv).err(),
                    Action::ScanNow => {}
                    // Windows asks before it deletes anything. Files Shipyard binned go too,
                    // and leave the undo list the next time undo is tried.
                    Action::EmptyBin => {
                        platform::empty_bin();
                    }
                    Action::ToggleLogin => {
                        let on = platform::launches_at_login().unwrap_or(false);
                        failed = platform::set_launch_at_login(!on).err();
                    }
                    Action::Quit => {
                        tray = None;
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                }
                if let Some(t) = &tray {
                    app.refresh(t);
                }
                if let Some(message) = failed {
                    platform::alert(&message);
                }
                due = Some(Instant::now());
            }
            _ => {}
        }

        if due.is_some_and(|d| d <= Instant::now()) {
            if app.scanning {
                app.scan_again = true;
                due = None;
            } else {
                app.scanning = true;
                due = None;
                let (proxy, args) = (scan_proxy.clone(), app.args.clone());
                std::thread::spawn(move || {
                    let _ = proxy.send_event(UserEvent::Scanned(scan_in_helper(&args)));
                });
            }
        }
        *control_flow = match due {
            Some(d) => ControlFlow::WaitUntil(d),
            None => ControlFlow::Wait,
        };
    });
}

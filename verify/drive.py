"""Uses Shipyard the way a person does, with the real mouse on the tray icon, and takes pictures.

Windows only, and it takes over the mouse, so it is meant for the test machine. It works in
folders of its own, but Move to Recycle Bin uses the real one:
    python verify/drive.py <shipyard.exe> <folder for the pictures>
"""
import ctypes as c
import ctypes.wintypes as w
import subprocess, sys, tempfile, time
from pathlib import Path

from PIL import ImageGrab
from reportlab.pdfgen import canvas

exe, out = (Path(p).resolve() for p in sys.argv[1:3])
out.mkdir(parents=True, exist_ok=True)
user = c.windll.user32
user.SetProcessDpiAwarenessContext(c.c_void_p(-4))
user.FindWindowW.restype = w.HWND
user.SendMessageW.restype = user.GetSubMenu.restype = c.c_void_p
user.SendMessageW.argtypes = [w.HWND, w.UINT, c.c_size_t, c.c_ssize_t]
user.GetSubMenu.argtypes = [c.c_void_p, c.c_int]
user.GetMenuItemCount.argtypes = [c.c_void_p]
user.GetMenuItemRect.argtypes = [w.HWND, c.c_void_p, w.UINT, c.POINTER(w.RECT)]
user.GetMenuStringW.argtypes = [c.c_void_p, w.UINT, w.LPWSTR, c.c_int, w.UINT]
failed = []


def check(ok, what):
    print(("ok    " if ok else "FAIL  ") + what, flush=True)
    if not ok:
        failed.append(what)


def picture(name):
    ImageGrab.grab().save(out / f"{name}.png")


def until(test, secs=10):
    end = time.time() + secs
    while time.time() < end:
        got = test()
        if got:
            return got
        time.sleep(0.1)


def move(x, y):
    p = w.POINT()
    user.GetCursorPos(c.byref(p))
    for i in range(1, 11):
        user.SetCursorPos(int(p.x + (x - p.x) * i / 10), int(p.y + (y - p.y) * i / 10))
        user.mouse_event(1, 0, 0, 0, 0)
        time.sleep(0.015)


def click(x, y, right=False):
    move(x, y)
    time.sleep(0.1)
    user.mouse_event(8 if right else 2, 0, 0, 0, 0)
    user.mouse_event(16 if right else 4, 0, 0, 0, 0)


def escape(times=3):
    for _ in range(times):
        user.keybd_event(0x1B, 0, 0, 0)
        user.keybd_event(0x1B, 0, 2, 0)
        time.sleep(0.1)


class Icon(c.Structure):
    _fields_ = [("size", w.DWORD), ("hwnd", w.HWND), ("id", w.UINT), ("guid", c.c_byte * 16)]


def icon_at():
    found = []

    @c.WINFUNCTYPE(c.c_bool, w.HWND, w.LPARAM)
    def look(h, _):
        pid = w.DWORD()
        user.GetWindowThreadProcessId(w.HWND(h), c.byref(pid))
        if pid.value == app.pid:
            for n in range(4):
                r = w.RECT()
                if c.windll.shell32.Shell_NotifyIconGetRect(c.byref(Icon(c.sizeof(Icon), h, n)), c.byref(r)) >= 0:
                    found.append(((r.left + r.right) // 2, (r.top + r.bottom) // 2))
        return True
    user.EnumWindows(look, 0)
    return found and found[0]


def items(menu):
    got = []
    for i in range(user.GetMenuItemCount(menu)):
        text, r = c.create_unicode_buffer(400), w.RECT()
        user.GetMenuStringW(menu, i, text, 400, 0x400)
        user.GetMenuItemRect(None, menu, i, c.byref(r))
        got.append((text.value, ((r.left + r.right) // 2, (r.top + r.bottom) // 2), user.GetSubMenu(menu, i)))
    return got


def open_menu():
    """A right click on the icon. Windows 11 keeps new icons behind the small arrow."""
    for _ in range(3):
        at = until(icon_at, 5)
        if not at:
            return []
        click(*at, right=True)
        shown = until(lambda: user.FindWindowW("#32768", None), 2)
        if shown:
            time.sleep(0.4)
            return items(user.SendMessageW(shown, 0x01E1, 0, 0))
        click(*at)  # The arrow opens with a left click.
        time.sleep(1)
    return []


def pick(name, choice=None, show=None):
    menu = open_menu()
    item = next((i for i in menu if i[0].startswith(name)), None)
    check(item, f"the menu has '{name}' in {[i[0] for i in menu if i[0]]}")
    if not item:
        return escape()
    if not choice:
        click(*item[1])
        return time.sleep(1)
    move(*item[1])
    time.sleep(0.9)
    inner = items(item[2])
    if show:
        picture(show)
    found = next((i for i in inner if i[0].startswith(choice)), None)
    check(found, f"'{name}' offers '{choice}' in {[i[0] for i in inner if i[0]]}")
    if not found:
        return escape()
    # Sideways first, as a hand does, so the pointer does not cross another item on the way.
    move(found[1][0], item[1][1])
    click(*found[1])
    time.sleep(1.2)


root = Path(tempfile.mkdtemp(prefix="yard"))
dl, docs, apps = (root / n for n in ("dl", "docs", "apps"))
for p in (dl, docs, apps):
    p.mkdir()


def pdf(name, *lines):
    page = canvas.Canvas(str(dl / name))
    for i, line in enumerate(lines):
        page.drawString(72, 760 - i * 20, line)
    page.save()


pdf("Invoice.pdf", "Amazon.com", "Invoice", "Invoice date: March 3, 2026", "Total due: $12.00")
(dl / "holiday.zip").write_bytes(b"one" * 50)
(dl / "copy of holiday.zip").write_bytes(b"one" * 50)
(dl / "notes & plans.txt").write_text("hello")
app = subprocess.Popen([str(exe), "--downloads", str(dl), "--documents", str(docs), "--apps", str(apps), "--state", str(root / "state.json")])
try:
    check(until(icon_at, 15), "the icon is in the tray")
    time.sleep(13)
    open_menu()
    picture("1-menu")
    escape()
    pick("Invoice.pdf", "Rename and Move", show="2-offer")
    moved = until(lambda: next(iter(docs.rglob("2026-03-03*.pdf")), None), 5)
    check(moved and not (dl / "Invoice.pdf").exists(), f"the invoice is renamed and filed: {moved and moved.relative_to(docs)}")
    pick("Undo: 2026-03-03")
    check((dl / "Invoice.pdf").exists() and not moved.exists(), "Undo puts it back under its old name")
    time.sleep(8)
    twin = next((i[0] for i in open_menu() if "holiday" in i[0]), "holiday")
    escape()
    pick(twin, "Move to Recycle Bin", show="3-same-file")
    left = [p.name for p in dl.glob("*holiday*")]
    check(len(left) == 1 and left[0] != twin, f"the extra copy goes to the Recycle Bin and the first one stays: {left}")
    pick(f"Undo: {twin}")
    check((dl / twin).exists(), "Undo brings it back out of the Recycle Bin")
    time.sleep(8)
    pick("notes", "Keep in", show="4-no-suggestion")
    check(until(lambda: any(docs.rglob("notes & plans.txt")), 4), "Keep files the notes")
    (dl / "new file.txt").write_text("later")
    time.sleep(9)
    check(any(i[0].startswith("new file") for i in open_menu()), "a new download shows up by itself")
    picture("5-new-file")
    escape()
    pick("Invoice.pdf", "Skip")
    time.sleep(7)
    pick("Scan Now")
    time.sleep(3)
    offers = [i for i in open_menu() if i[0].startswith("Invoice.pdf")]
    check(offers and not any(t.startswith("Rename") for t, *_ in items(offers[0][2])), "a skipped file is not offered again")
    picture("6-after-skip")
    escape()
    check(app.poll() is None, "it did not crash")
    pick("Quit Shipyard")
    check(until(lambda: app.poll() is not None, 5) and app.returncode == 0, "Quit ends it cleanly")
finally:
    picture("7-last")
    app.kill()

print(f"\n{len(failed)} failed" if failed else "\nall passed")
sys.exit(bool(failed))

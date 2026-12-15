Download `shipyard.exe` and run it. There is no installer.

**The first time, Windows may say "Windows protected your PC".** It says that about any new app that is not signed. Choose **More info**, then **Run anyway**. It asks once.

**If there is no "Run anyway" button,** Smart App Control is on, and it blocks unsigned apps it does not know. Shipyard will not run there. Please don't turn Smart App Control off just for this.

Shipyard then lives in the tray, at the right end of the taskbar. Windows 11 puts new icons behind the small arrow; drag it out to keep it in view.

To check the download, compare it with `shipyard.exe.sha256`:

```
Get-FileHash shipyard.exe
```

Or ask GitHub which commit it was built from: `gh attestation verify shipyard.exe --repo Mitchymayo/shipyard-windows`

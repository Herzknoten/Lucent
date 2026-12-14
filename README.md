# Herzbar

> Herzbar is Herzknoten's bar for Windows. It began as a fork of [Lucent](https://github.com/Ayoub-Yone/Lucent) by Ayoub-Yone (MIT) and was renamed in build 2.1.5-143; the first start copies settings, layout, notes and pins from `%APPDATA%\lucent`. The text below is upstream's README and still describes Lucent.

# Lucent (upstream README)

> **This fork (Herzknoten/Lucent)** adds a "Stack" widget category and a Windows-style bar layout on top of upstream Lucent:
>
> - **Tasks** (Todoist, today + overdue, tick tasks off from the flyout), **Pull Requests** (your open PRs with CI and review state), **Alerts** (ntfy topics, polled every minute), **Stack Feed** (any JSON endpoint, see below) and **Web Panel** (one of your web apps in a pop-out window above the tile; sign-ins persist).
> - **Full-width bar zones**: with Settings › Dock › full width on, apps and search sit on the left, widgets in the middle, and the tray side (status, toggles, alerts, clock) on the right.
> - **Win+1 … Win+9, Win+0** open or focus the Nth app on the bar, like the Windows taskbar (active whenever Lucent handles the Windows key).
> - Performance: languages other than English/French load on demand (main bundle 1.03 MB → 0.41 MB), and a failing glass capture no longer retries in a tight loop.
>
> Configure everything under Settings › Integrations. Stack feed format (every field optional):
>
> ```json
> { "title": "Backlog", "value": 12, "unit": "open", "status": "ok|warn|alert|idle", "detail": "3 due today",
>   "url": "https://…", "items": [{ "title": "…", "detail": "…", "status": "warn", "url": "https://…" }] }
> ```
>
> Per-feed request headers (e.g. Cloudflare Access service tokens) go in the encrypted "Request headers" secret as `{"<feed id>": {"Header": "value"}}`.

Floating widget dock that replaces the Windows 10/11 taskbar (x64).

### [Download the latest Lucent for Windows](https://github.com/Ayoub-Yone/Lucent/releases/latest)

1. On that page, under **Assets**, click `Lucent_<version>_x64-setup.exe`.
2. Run it. If SmartScreen warns you (the app is not signed), click **More info**, then **Run anyway**.
3. The bar appears at the bottom of the screen. Press **Ctrl + Alt + Shift + R** at any time to get the Windows taskbar back.

[Support the project on Ko-fi](https://ko-fi.com/ayoubyone)

![The Lucent bar at the bottom of the screen](docs/lucent-dock.png)

Pinned and open apps, built-in search, music, calendar, AI usage, system stats, volume and clock in a single bar.

![Widgets: search, music, calendar, AI usage, CPU, volume, clock](docs/lucent-widgets.png)

## Supported systems (x64)

- **Windows 11** and **Windows 10**: every feature. Live liquid glass needs Windows 10 version 2004 or later; on older builds the dock keeps a frosted surface.
- **Windows 8.1**: experimental, not yet tested on a real PC. The dock starts with the frosted surface. It needs the WebView2 runtime (version 109, the last one for Windows 8.1) and the Universal C Runtime update (KB2999226).

## Verify the download

Each release's notes give the SHA-256 hash of the installers. To compare:

```powershell
Get-FileHash .\Lucent_*_x64-setup.exe -Algorithm SHA256
```

## Good to know

- **Ctrl + Alt + Shift + R** restores the Windows taskbar at any time (also: right-click the dock › "Restore and quit").
- **Hide the dock automatically** (Settings › Dock): the bar hides when the cursor moves away and comes back at the bottom edge of any screen.
- Automatic updates: the app checks GitHub Releases for new versions (no other data is sent).
- No telemetry. Your data stays in `%APPDATA%\lucent`.
- **Coming from WinGloss or WinGlass** (the former names): installing Lucent removes the old app, and the first start copies your settings, layout, pinned apps and images from `%APPDATA%\wingloss` (or `%APPDATA%\winglass`). The old folder stays as a backup.
- **Windows key**: opens the Lucent menu, and a second press closes it. Shortcuts like Win+E, Win+D or Win+Shift+S still work. If the dock stops answering, Ctrl+Alt+Shift+R restores the Windows taskbar.
- **Start button**: right-click it to use your own image or GIF, as a square icon or a wide banner.
- The app's interface is in English, French and 12 other languages, Arabic and Persian right to left (Settings › General).

## Build from source

Requirements: Windows 10/11 x64, Node 20+, Rust stable (MSVC), WebView2.

```bash
npm ci
npm run build                       # TypeScript check + bundle
cd src-tauri && cargo test --lib    # backend tests
cd .. && npm run tauri build        # NSIS + MSI installers in <target>/release/bundle/
npm run tauri dev                   # run in development
```

Standard release profile (`opt-level = "z"`, thin LTO, stripped symbols), no packer and no unusual linker options. The executable embeds a Windows manifest: `asInvoker` (never admin rights) and the supported Windows versions.

Stack: Tauri v2 (Rust, `windows` crate), React 19, TypeScript, Tailwind CSS v4, WebGL2.

## Antivirus transparency

An unsigned NSIS installer is sometimes flagged by one or two antivirus heuristics (false positive). These are the sensitive system APIs Lucent uses, and why:

| API | Why | When |
|---|---|---|
| DXGI desktop duplication + `WDA_EXCLUDEFROMCAPTURE` | The liquid glass shows what is behind the dock. Frames stay in memory, never saved or sent. | Liquid glass theme or Settings open, Windows 10 2004+ |
| `SetWinEventHook` (out of process) | Know which window comes to the foreground, to hide the dock in front of a fullscreen game. | Always |
| `SetWindowsHookEx(WH_MOUSE_LL)`, read-only | Spot a click on a window's Minimize button for the window animation. | Only when window animations are on |
| `SendInput` | Ctrl+V to paste a clipboard item back, media keys, Windows key. | On a user click |
| `AddClipboardFormatListener` | Clipboard history. Copies from password managers are ignored. | Only with the Clipboard widget |
| Registry `NotifyIconSettings` / `TrayNotify\IconStreams` | List the hidden notification-area icons. | When the ^ chevron opens |
| SetupAPI, `DeviceIoControl` (disk number), `CM_Request_Device_EjectW` | List USB sticks and drives, "Safely remove hardware". Nothing is forced: a drive in use is refused. | Only with the Eject USB widget |

Lucent never reads or writes another process's memory, injects no code and creates no remote threads. Network: GitHub Releases (updates) and the services you configure (Open-Meteo weather by default). No telemetry.

## Code signing policy

Installers are normally built by GitHub Actions from this public repository (`.github/workflows/release.yml`). When an installer is rebuilt outside that workflow, the release notes give the source commit and the SHA-256 hash of each file.
Automatic updates are signed with a dedicated key. Only the maintainer, Ayoub-Yone, approves published versions.
Lucent collects no personal data.

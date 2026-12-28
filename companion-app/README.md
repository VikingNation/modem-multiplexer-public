# Modem Multiplexer Companion

A small Windows program that shows the Modem Multiplexer's own web pages in a window, so you don't need a browser tab. It is built with [Tauri 2](https://v2.tauri.app/). It has no modem code: everything you see comes from the multiplexer, which must be running.

It is a program of its own: building one does not build the other. The release zip has both, and `Start-Mux-GUI.bat` starts both.

## Use

Double-click `Start-Mux-GUI.bat`. Or, with the multiplexer already running, start `mux-companion.exe`. It connects to `http://127.0.0.1:8088`, or to the address you used last. An address given as an argument (`mux-companion.exe http://127.0.0.1:8090`) is used instead.

If the multiplexer isn't running, the connect screen says so. Start the multiplexer, then press **Try again**. If it stops while its page is open, the page says "multiplexer not reachable" and carries on by itself when the multiplexer is back.

The **Multiplexer** menu has:

- **Status page** and **Reload**
- **Open in web browser**
- **Change address…**, which goes back to the connect screen
- **Exit**, the same as closing the window

**Closing the window also shuts down the multiplexer and its modem programs**, as **Shut down** on the status page does. It asks first only if a callsign is in a session. With the multiplexer on another PC, only the window closes.

Links to other sites, mail addresses and the user guide PDF open in your default browser or mail program.

## Build

You need Rust, the Microsoft C++ Build Tools ("Desktop development with C++") and WebView2, which is part of Windows 11. Node.js and the Tauri command-line tool are not needed.

This repository is often kept in OneDrive, so put the build output somewhere else. In PowerShell, from this folder:

```powershell
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\Temp\mux-companion-target"
cargo test
cargo build --release
& "$env:CARGO_TARGET_DIR\release\mux-companion.exe"
```

The `.exe` is all you need; copy it wherever you like. There is no installer. The release's copy has a GnuPG signature (`mux-companion.exe.asc`) but no Windows code signature, so Windows may warn about it.

## Limits

- Only `http://` addresses. If you leave out the port, 8088 is used. Port 80 can't be used.
- One multiplexer at a time.
- With the multiplexer on another PC, its own rules apply: this window shows only the pairing page until you pair it. On the other PC, open **Phones/Tablets** and press **Show QR code** (its address opens only then, or once a device is paired). Type the address shown there in this app's connect screen, then the code on the pairing page. After that the window can watch, change the TX modem and Force disconnect; everything else works only on the multiplexer's own PC.
- The multiplexer must be 0.1.0-beta4 or later (`/api/hello`).
- If an address accepts the connection but doesn't answer, the window can freeze for up to 5 seconds when changing page.

## Files it keeps

- `%APPDATA%\net.k3jsj.modemmux.companion\settings.json`: the address
- `%LOCALAPPDATA%\net.k3jsj.modemmux.companion\`: WebView2's own data

## How it is kept safe

- The multiplexer's pages can't call anything in this program. Only the built-in connect screen can, and it has two commands: read the remembered address, and connect (`build.rs`, `capabilities/connect-screen.json`).
- The window shows only the connect screen and the multiplexer. Before each page it checks that a multiplexer answers at that address.
- Only `http`, `https` and `mailto` links are passed to Windows.

| File | |
|---|---|
| `src/lib.rs` | The window, the menu, connecting, the remembered address |
| `src/address.rs` | Reading the typed address, and deciding where each link goes (tested) |
| `ui/` | The connect screen |

## Android and iOS: what remains

Nothing has been built or tried on a phone or tablet. The code has the layout Tauri needs (`src/lib.rs` with a mobile entry point).

**A phone doesn't need this app:** its web browser shows the same pages, and the multiplexer's **Phones/Tablets** page pairs it for control with a QR code. An app would add only an icon and a window of its own.

Work in this app, for both:

- **A way back to the connect screen.** Phones have no menu bar.
- **Links that ask for a new tab.** Tauri's new-tab handler doesn't exist on phones, so these links need another way to the browser.
- **Permission to use plain `http://`**, which both systems block or restrict by default (details below).
- App icons (`cargo tauri icon`), signing, and a check of the pages on small screens.

**Android** (can be built on Windows):

1. Install Android Studio, and in its SDK Manager the SDK Platform, Platform-Tools, Build-Tools, Command-line Tools and NDK. Set `JAVA_HOME`, `ANDROID_HOME` and `NDK_HOME`.
2. `rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android`
3. `cargo install tauri-cli --version "^2"`, then `cargo tauri android init` and `cargo tauri android dev`.
4. Tauri's project allows plain `http://` only in debug builds (`usesCleartextTraffic` in `gen/android/app/build.gradle.kts`). A release build needs it too.

**iOS** (needs a Mac):

1. Install Xcode (the full program) and CocoaPods.
2. `rustup target add aarch64-apple-ios x86_64-apple-ios aarch64-apple-ios-sim`
3. `cargo tauri ios init` and `cargo tauri ios dev`.
4. Add an `Info.ios.plist` next to `tauri.conf.json` with an App Transport Security exception for plain `http://` and the text for the local network permission question (`NSLocalNetworkUsageDescription`). Check Apple's current rules for both.
5. An Apple Developer account is needed to distribute it.

See Tauri's [prerequisites](https://v2.tauri.app/start/prerequisites/) for the current list.

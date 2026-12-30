<p align="center"><img src=".github/assets/hero.svg" alt="Nyx: a Turkish voice assistant for Windows" width="100%"></p>

<p align="center"><b>English</b> · <a href="README.tr.md">Türkçe</a> · <a href="README.de.md">Deutsch</a></p>

Nyx is a voice assistant for Windows that understands **Turkish**, and **English** when you type it. It controls your LED strip, music, volume, apps and screen. Speech recognition and chat run on your PC. Written in Rust.

## Features

- Wake word "Nyx" or push-to-talk, with offline speech-to-text
- Spoken Turkish replies and chat with a local model
- BLE LED strips (Lotus Lantern / ELK-BLEDOM) that react to music, screen and games
- A Turkish and an English interface, switched while it runs
- An island at the top of the screen for music, lyrics, volume and downloads
- A pixel mascot on the desktop
- A screen agent that clicks and types for you
- Reminders, calculator, weather, clipboard history, Spotify
- Meeting notes: writes down what the microphone hears, on your computer, and sums it up
- Answers Claude Code permission requests from the island
- Your own tools through MCP

## Commands

Spoken commands are in Turkish; English names and words inside them are understood too. When English is chosen in the settings, typed commands are English, such as `turn the lights off in ten minutes`.

| Say | Meaning |
|---|---|
| `ışıkları aç` | turn the lights on |
| `ışığı mavi yap` | make the light blue |
| `sesi yüzde 40 yap` | set volume to 40% |
| `ekran parlaklığını azalt` | dim the screen |
| `20 saniye sonra ışığı kapat` | turn the light off in 20 seconds |
| `saat kaç` | what time is it |

[All fixed Turkish commands](crates/intent/data/phrases.tr.json)

## How it works

<p align="center"><img src=".github/assets/akis.svg" alt="Path of a spoken command" width="100%"></p>

Fixed rules are tried first, then the local model, then cloud help if you turned it on. "Önce buluta sor" in the settings asks the cloud before the local model; private sentences still stay on the PC. A model can only run commands from an allowed list.

## Privacy and safety

Risky actions need your click on an approval card. Models, memory and the command log stay on your PC. The internet is used for model downloads, weather, lyrics, song recognition, exchange rates, your calendar link, Spotify, optional cloud help and the written chat when you pick a cloud model there.

## Install

You need Windows 11, [Rust](https://rustup.rs) and GCC (`x86_64-pc-windows-gnu`). An NVIDIA GPU is recommended.

```powershell
git clone https://github.com/Gear2Head/nyx.git
```

```powershell
cargo build --release --manifest-path nyx/Cargo.toml
```

```powershell
.\nyx\target\release\nyx.exe
```

For voice commands open **Ayarlar** (Settings) and press **Modelleri indir** (Download models). The download is several GB. In English they are **Settings** and **Download models**; the language is chosen in the settings.

Updates: the tray menu has “Güncelleme…”. The automatic check of GitHub's releases is off until you turn it on.

### Build the installer

With [Inno Setup](https://jrsoftware.org/isinfo.php) 6.3 or newer (`winget install JRSoftware.InnoSetup`), and Nyx closed:

```powershell
powershell -ExecutionPolicy Bypass -File nyx\installer\build.ps1
```

It leaves `Nyx-Setup-{version}-x64.exe` in `nyx\target\installer` and prints its SHA-256. Nothing is uploaded. The installer needs no administrator rights; uninstalling keeps your settings and models unless you say otherwise.

The installer is not signed, so Windows may show “Windows protected your PC”. If you built it yourself, or its SHA-256 is the one on the release page, choose **More info**, then **Run anyway**.

| Shortcut | Does |
|---|---|
| `Win+Alt+N` | Hold to talk |
| `Ctrl+Win` | Hold to dictate at the cursor; press twice to go on hands-free, once more to end it, `Esc` to drop it |
| `Win+Alt+Boşluk` | Type a command |
| `Win+Alt+I` | Island |
| `Win+Alt+X` | Action wheel |
| `Win+Alt+V` | Clipboard history |
| `Win+Alt+O` | Copy text from the screen |

The first two can be changed on the Asistan page.

## Status

Early version. Some features are not yet tested on real hardware: see [TODO.md](TODO.md).

## License

[MIT](LICENSE)

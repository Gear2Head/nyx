<p align="center"><img src=".github/assets/hero.svg" alt="Nyx: ein türkischer Sprachassistent für Windows" width="100%"></p>

<p align="center"><a href="README.md">English</a> · <a href="README.tr.md">Türkçe</a> · <b>Deutsch</b></p>

Nyx ist ein Sprachassistent für Windows, der **Türkisch** versteht, getippt auch **Englisch**. Er steuert LED-Streifen, Musik, Lautstärke, Programme und Bildschirm. Spracherkennung und Chat laufen auf deinem PC. In Rust geschrieben.

## Funktionen

- Aktivierungswort "Nyx" oder Push-to-Talk, Spracherkennung offline
- Gesprochene türkische Antworten und Chat mit einem lokalen Modell
- BLE-LED-Streifen (Lotus Lantern / ELK-BLEDOM), die auf Musik, Bildschirm und Spiele reagieren
- Oberfläche auf Türkisch und Englisch, im laufenden Betrieb umschaltbar
- Eine Insel am oberen Bildschirmrand für Musik, Liedtexte, Lautstärke und Downloads
- Ein Pixel-Maskottchen auf dem Desktop
- Ein Bildschirmagent, der für dich klickt und tippt
- Erinnerungen, Rechner, Wetter, Zwischenablage-Verlauf, Spotify
- Besprechungsnotizen: schreibt auf deinem Computer mit, was das Mikrofon hört, und fasst es zusammen
- Beantwortet Berechtigungsanfragen von Claude Code in der Insel
- Eigene Werkzeuge über MCP

## Befehle

Gesprochene Befehle sind Türkisch; englische Namen und Wörter darin werden auch verstanden. Ist in den Einstellungen Englisch gewählt, tippt man Befehle auf Englisch, etwa `turn the lights off in ten minutes`.

| Sage | Bedeutung |
|---|---|
| `ışıkları aç` | Licht einschalten |
| `ışığı mavi yap` | Licht blau machen |
| `sesi yüzde 40 yap` | Lautstärke auf 40 % |
| `ekran parlaklığını azalt` | Bildschirm dunkler |
| `20 saniye sonra ışığı kapat` | Licht in 20 Sekunden ausschalten |
| `saat kaç` | Wie spät ist es |

[Alle festen türkischen Befehle](crates/intent/data/phrases.tr.json)

## So funktioniert es

<p align="center"><img src=".github/assets/akis.svg" alt="Weg eines Sprachbefehls" width="100%"></p>

Zuerst feste Regeln, dann das lokale Modell, zuletzt die Cloud, falls aktiviert. „Önce buluta sor“ in den Einstellungen fragt die Cloud vor dem lokalen Modell; private Sätze bleiben auf dem PC. Ein Modell kann nur erlaubte Befehle ausführen.

## Datenschutz und Sicherheit

Riskante Aktionen brauchen deinen Klick auf einer Bestätigungskarte. Modelle, Gedächtnis und Befehlsprotokoll bleiben auf deinem PC. Das Internet wird für Modell-Downloads, Wetter, Liedtexte, Liederkennung, Wechselkurse, deinen Kalenderlink, Spotify, die optionale Cloud-Hilfe und den Textchat genutzt, wenn du dort ein Cloud-Modell wählst.

## Installation

Du brauchst Windows 11, [Rust](https://rustup.rs) und GCC (`x86_64-pc-windows-gnu`). Eine NVIDIA-Grafikkarte wird empfohlen.

```powershell
git clone https://github.com/Gear2Head/nyx.git
```

```powershell
cargo build --release --manifest-path nyx/Cargo.toml
```

```powershell
.\nyx\target\release\nyx.exe
```

Für Sprachbefehle **Ayarlar** (Einstellungen) öffnen und **Modelleri indir** (Modelle herunterladen) drücken. Der Download ist mehrere GB groß. Auf Englisch heißen sie **Settings** und **Download models**; die Sprache wählt man in den Einstellungen.

Updates: „Güncelleme…“ im Infobereich-Menü. Die automatische Suche nach GitHub-Releases ist aus, bis du sie einschaltest.

### Installationsdatei bauen

Mit [Inno Setup](https://jrsoftware.org/isinfo.php) 6.3 oder neuer (`winget install JRSoftware.InnoSetup`) und geschlossenem Nyx:

```powershell
powershell -ExecutionPolicy Bypass -File nyx\installer\build.ps1
```

Danach liegt `Nyx-Setup-{Version}-x64.exe` in `nyx\target\installer`, und die SHA-256-Summe wird angezeigt. Nichts wird hochgeladen. Die Installation braucht keine Administratorrechte; beim Deinstallieren bleiben Einstellungen und Modelle, außer du willst sie löschen.

Die Datei ist nicht signiert, deshalb kann Windows „Der Computer wurde durch Windows geschützt“ melden. Hast du sie selbst gebaut oder stimmt ihre SHA-256-Summe mit der auf der Release-Seite überein, wähle **Weitere Informationen** und dann **Trotzdem ausführen**.

| Tastenkürzel | Aktion |
|---|---|
| `Win+Alt+N` | Zum Sprechen halten |
| `Ctrl+Win` | Halten und diktieren, der Text landet am Cursor |
| `Win+Alt+Boşluk` | Befehl tippen |
| `Win+Alt+I` | Insel |
| `Win+Alt+X` | Aktionsrad |
| `Win+Alt+V` | Zwischenablage-Verlauf |
| `Win+Alt+O` | Text vom Bildschirm kopieren |
| `Win+Alt+S` | Teil des Bildschirms oder das angeklickte Element als Bild kopieren |

## Stand

Frühe Version. Manche Funktionen sind noch nicht auf echter Hardware getestet: siehe [TODO.md](TODO.md).

## Lizenz

[MIT](LICENSE)

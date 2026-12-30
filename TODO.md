# Nyx: what is left

Last updated: 2026-12-29. All checks pass: fmt, clippy `-D warnings`, `cargo test --workspace` and `cargo test-hub` (3273 tests together).

## Done (on main)
- Light: Lantern's light code is moved into Nyx. The screen colour fix (OKLCh hue and GPU mip in linear light) is in. A saved light is dialled with its address type, found again with a short background scan and kept up with `MaintainConnection`.
- Skeleton: the hub window and tray, a single instance, waiting while Lantern holds the light, a one-time import of Lantern's settings. Windows starts Nyx, not Lantern.
- Hub pages: Hub, Işık, Asistan, Medya, Sistem, Pano and Ayarlar.
- Command matching (`crates/intent`): the Turkish phrase table, negation, "someone else's light" refused. A heard "kız" after a dimmable thing is "kıs"; a sentence that names the screen only matches screen phrases; Wi-Fi and Bluetooth off match only as written.
- Voice (`crates/voice`):
  - Vosk wake words "Nyx" and "Kubra", and the push-to-talk hotkey `Win+Alt+N`;
  - whisper large-v3-turbo q8 on the GPU with Silero VAD; seda-v0.1 on the CPU while a game or full-screen app has the GPU; Vosk last;
  - a Nyx wake needs a free-decoding check; a wake sentence nothing maps is dropped quietly (logged as "Yok sayıldı") instead of "Anlamadım".
- Voice commands: light (on/off, colour, level, steps up and down, also by an amount as in "yüzde 20 kıs"; an off light comes on at a step up or a set level), modes, scenes, apps, YouTube and Spotify search, media, volume (steps and a level), screen brightness (WMI panel and DDC/CI monitors, shown in the HUD), Wi-Fi and Bluetooth on/off (Bluetooth off asks again when the microphone is on Bluetooth; a timer only asks, never confirms), delays ("20 saniye sonra", "1 saat 30 dakika sonra", "10 dakika ve 30 saniye sonra", at most 8 waiting, up to 24 h) and "zamanlayıcıyı iptal et", the time, "dur".
- Waits (`crates/hub/src/wait.rs`): "Discord kapanınca ışığı kıs", "Blender açılınca …", "oyun kapanınca …", "indirme bitince haber ver", "şarkı bitince müziği durdur"; at most 5, each up to 6 h, in memory only; "neyi bekliyorsun", "beklemeyi bırak". Only the user's own words start one.
- Local model and cloud: Qwen with a grammar of allowed commands, then agy or Claude. Neither can turn a radio off; a timed sentence never goes to them. "Önce buluta sor" (off by default) asks the chosen account before any local model for what may leave (`goes_first` in `voice.rs`); what `talk::stays` and the secret filters hold back is answered here, and a cloud that fails is told and followed by the local model. The talk model loads as the wake word or the command bar opens and stays 10, 30 or 60 min; both local models leave the GPU to a game, a full screen or a screen task.
- Speech (`crates/tts`): audio.cpp voices (Nyx Doğal VoxCPM2, Pocket voices), Windows SAPI, modes, the Turkish text pipeline; voices live in `models\tts`. The old `tts-bench` folder is cleaned up. A fresh machine gets VoxCPM2 q8, which clones a public synthetic recording until Nyx's own is there; a voice that cannot speak is explained on the Asistan page.
- Island: notch, panel, music bar, peek pill, HUD (volume, light and screen brightness), per-app volume mixer with icons, listening bars that follow the microphone, monitor/DPI and speaker changes, progress seeking. The island and the desktop mate stay out of screen capture while a screen task runs.
- Desktop mate (`crates/mate`) and the pixel-girl skin.
- Kübra: a PowerShell policy limited to the `Lutheus Manage` folder, allowlisted verbs, a 10 s countdown for shutdown/restart, the spoken security code checked against a hash, an audit log. Her sentences and codes never reach the command log.
- Approval sheet on the island: "İptal" is the default, hold 1.2 s on "Onayla", voice only cancels, denied after 60 s. Only the user's own click or key holds it (low-level hooks tell injected input apart); when the hooks cannot be put in, the sheet says so and can only cancel.
- Spotify Web API: OAuth once, playlists and playback, volume on the playing device; a disconnect during sign-in reads "Giriş iptal edildi."
- Command log: opt-in, deletable, never audio; the Asistan page lists the newest 200 and "Düzelt" writes the right command (`fixed`); a typed correction stays while the list reloads.
- Nyxfall inside Nyx: "ekranda …" / "bilgisayarda …" starts `nyxfall.exe --nyx` as a child in a kill-on-close job; steps and progress in the voice pill, approvals on the island's sheet ("EKRAN · ONAY"), a calm edge glow. A stop word said first ("dur", "hey nyx dur", "tamam yeter") stops a task, so "müziği durdur" still pauses the music; "kapan" unloads the model, which otherwise stays 5 min. A goal the wake word brought that reads as talk ("ekranda çok güzel bir şey var", "… oynuyorum") does not start it. The `open` action takes built-in apps and Start menu shortcuts only, shells refused, no typing into consoles.
- Screen model, measured on 2026-12-29 (RTX 5070 Laptop, `nyxfall --bench`): UI-TARS stays the default, 10/10 with and without the list of controls, 6 GB. Holo2 has 10/10 with the list and 6/10 without, 4 GB; it takes over when UI-TARS does not fit beside the hub's models.
- Language (`crates/lang`): Turkish or English, kept as `language` in `hub.json`. A new install takes the display language of Windows (Turkish for Turkish, English for all others), an older settings file stays Turkish; "Dil · Language" in Ayarlar changes it, and the open windows with it. A third language is a variant with its tag and name.
- Interface in English: the `.slint` texts are Turkish in `@tr`, their English is in `translations/en` (Slint's bundled translations; how to add a text and the terms: `translations/GLOSSARY.md`). A test fails for a text without English. The tray menu, the update entry and the search of the settings are in `interface::pick`.
- English commands (`crates/english`): while English is chosen, a sentence is turned into the Turkish one that says the same ("turn the lights off in ten minutes" is "10 dakika sonra ışıkları kapat") before any rule looks at it, so every check made for Turkish holds for it. The patterns are in `data/rules.txt`; every word has to have its place in one, so a "don't" or "my neighbour's" is never passed over. Only the chosen language is tried. English nothing knows runs nothing.
- English on text, measured on 2026-12-29: 81 new commands and 66 other sentences, written after the rules, gave 67 hits (83 %) and 3 false triggers (4.5 %) the first time; since they were mended the whole set (317 and 221) has no miss and no false trigger, and keeps it as a test. The Turkish set (150 rows) passes its own test as before.
- English speech and talk, while English is chosen:
  - whisper listens for English; a streaming zipformer (sherpa-onnx, 310 MB, pinned by size and SHA-256) stands in for it on the CPU while a game has the GPU. "Modelleri indir" gets it only when English is chosen. The wake word, "dur" over her voice and Kübra stay Turkish.
  - The local model answers in English and is offered no command (`crates/talk/src/english.rs`).
  - Only a question that is surely about the world may go to a cloud (`nyx_english::public`, a list of what is allowed); every other English sentence stays on this PC. The test set has 235 private sentences, none of which goes, and 60 public ones, 54 of which may. Two batches written after the rules let through 9 of 54 and 11 of 67 the first time, mostly bare names ("what is falcon"). They are mended and in the set, but for what only names somebody or something ("who is Burak Kaya"): that may go.
  - Her Turkish lines are put into English where they are shown or spoken (`crates/english/data/replies.txt`): all 305 lines the English command set brings. A line the list does not know stays Turkish, whole, and a Turkish voice reads it.
  - English is read by Nyx Doğal (VoxCPM2) or an English Windows voice, never by the Turkish-only Pocket voices.
- Benchmarks (`cargo bench`), measured on 2026-12-29: a command is matched in 3 to 9 µs, a guess takes 1.3 to 1.8 ms, a block of sound 9 µs, the wake word check 0.13 µs.
- Installer (`installer/`): Inno Setup, for the user alone and without administrator rights; it waits for Nyx to end after an update, and uninstalling asks before it deletes settings, memory or models.
- Island: a screen reader reads what it shows (`island/access.rs`); the graphics card's load and, with an NVIDIA driver, its temperature.
- Lantern: no strobe prompt (the user's choice); the flash limiter still applies to the software strobes.

## Open
- [ ] **English on the real PC.** All rates so far are on text; how well real speech is heard is not known.
  1. Ayarlar, "Dil · Language": English. Then "Modelleri indir" (about 310 MB more). The recogniser line must read "Whisper, İngilizce".
  2. Turn the command log on (Asistan page) and clear it.
  3. Say "Nyx", wait for the sound, then each of the first 50 sentences of `crates/english/testdata/unseen.en.txt` that have a Turkish side, at a normal distance. Count the ones heard word for word and the ones that did the right thing (the log shows what was heard).
  4. The same 50 with a full-screen game running: the line must read "İngilizce yedek model, işlemcide". Count again.
  5. Say 20 of the sentences whose Turkish side is "-" after "Nyx": nothing may run. Then leave an English film on for 30 minutes: nothing may run and she may not wake.
  6. Write both counts beside the rates above. Below 45 of 50 with whisper, look at what was misheard first; the spare model may be weaker.
  7. Listen to the voices: `cargo test -p nyx-tts --target-dir target/test -- --ignored --test-threads 1 windows_voice_speaks_english` (needs an English voice in the Windows settings), then ask Nyx Doğal "what time is it", "what is 5 feet 11 inches in centimeters" and "tell me a joke". Note numbers, times and names read wrong.
  8. Talk for five minutes in English ("I'm tired today", "what is my sister's name"): the answers must be English, claim nothing she did not do, and "my sister Anna is ill" may not reach the cloud (the usage page shows what went out).
  9. Back to Türkçe: the usual Turkish commands work as before.
- [ ] **English, still open**:
  - Over her own voice only "Nyx" and "dur" cut her; "stop" works once she listens. The small Turkish Vosk model that listens there has no English words.
  - "Nyx" is found by a Turkish model; if an English speaker is not heard, it needs a wake model of its own.
  - Rare lines (a file that cannot be read, set-up and voice-owner steps, long lists, the pages of the hub) are Turkish still; add them to `replies.txt`.
  - English that no rule knows never becomes a command, not even through the local model.
  - Kübra and her code are Turkish only; what is said to her while English is chosen stays on this PC.
  - "Set a timer for ten minutes" makes a reminder in ten minutes, as Turkish has no bare timer, so "cancel the timer" does not end it; "cancel the reminder" does.
- [ ] **Coding agents** (`crates/bridge`, tray "Ajanlar"): live test with Claude Code on Windows (connect, approve, deny, a question, Nyx closed, the status line quota, disconnect); needs a Claude Code new enough for hook `args`. Also live: a long command scrolled to its end, a second request in line, folding, a multi-select question, the user's own status line under Nyx's, the shown difference before settings are written. Plans stay in the terminal. Other agents (Codex, Gemini CLI, Antigravity, Cursor): none tried live yet; connect, a session on the card, disconnect for each, and approve, deny and no answer with Codex; check that each one's shell on Windows starts `nyx.exe` and gets its reply.
- [ ] **Live tests** of the everyday commands (`crates/handy`): listing and joining saved Wi-Fi networks (also with location access off), connecting a paired Bluetooth headset and speaker, screen time over a day with a lock and a film, the rain warning on a rainy day, a screenshot on a second monitor.
- [ ] **Live tests** on the real desktop:
  - a real "Nyx" still wakes her and chatter does not; Vosk sometimes hears Kubra for Nyx;
  - the microphone bars, TTS mouth sync, mate drag;
  - the Kübra and screen approval sheets with a real click and key; the island and mate out of Nyxfall's screenshots;
  - Nyxfall end to end ("ekranda Not Defteri'ni aç"), "dur", "kapan", the 5 min unload;
  - Wi-Fi and Bluetooth on/off (and the Bluetooth microphone warning on a real headset), screen brightness on the laptop panel and a DDC/CI monitor, a timer that fires during a conversation;
  - waits: Discord and Steam closed to the clock and quit, a game that loads, a Chrome and a Firefox download, the end of a Spotify song with and without crossfade;
  - Spotify sign-in, playlists and playback.
- [ ] **Owner identity, on the real PC** (needs microphone and camera): download and enroll from Ayarlar; "hey nyx" greets; another voice is asked and recorded; the red sign, the island's count, watch and delete; measure the thresholds in `crates/identity/src/decide.rs`.
- [ ] **Clean install voices, live** (never run): on a PC without the old voice files, "Modelleri indir", then hear "Nyx Doğal" speak with the stand-in; without an NVIDIA card the page says why Windows speaks. The fast Pocket voices need a gguf; their official weights are public only as safetensors.
- [ ] **LoRA fine-tune** of a 1.5B model on the command log and its corrections (idea, nothing started).
- [ ] **Live tests of the island smoothness and top wake strip** (never run): clicking maximised browser tabs under the 240 × 10 DIP top wake zone passes straight through without opening the panel; resting the pointer in the wake zone still leans and opens the panel (longer dwell over maximised tabs); wheel, middle click and file drag onto the closed notch still work; 0 % CPU while the island rests idle.
- [ ] **Live tests of the island extras** (never run): wheel and middle click on the closed island; the activity pill with a timer, an Explorer copy and a browser download; microphone/camera dots; a Bluetooth headset's battery on connect; the model list's RAM/VRAM and "Boşalt"; the weather scene.
- [ ] **Live tests of the media band** (never run): a real LRCLIB answer for a Spotify song, word highlighting, the local translation, picking among two players, switching the output device (it goes through the undocumented `IPolicyConfig`).
- [ ] **Live tests of the file band** (never run): dragging files onto the closed and open island and the drop zones; shelf, image conversion, zip, copy path; finding text on the screen; reading a QR code; LocalSend to a phone (discovery, PIN, progress; Windows Firewall may ask once).
- [ ] **Live tests of the written chat** (never run; command bar, speech bubble or Ctrl+S): the local model with a long answer and "Durdur"; a sentence said to Nyx meanwhile; Claude (streams) and Agy (comes at once); Ollama and LM Studio with the model list; a real OpenAI, Google AI or OpenRouter key saved, used after a restart and deleted; "şifrem …" refused for a cloud; copying an answer and a code block; two monitors with different scaling. A message is one line; the CLIs answer with their fixed small models.
- [ ] **Live tests of "Önce buluta sor" and the warm-up** (never run): a question, talk and the written chat with agy and with Claude, the PC offline, signed out and a CLI that hangs; the talk model loading at "Nyx" and with the command bar beside the voice on 8 GB of VRAM (which one goes to the CPU or gets no room); both models gone from the GPU when a game, a full screen or a screen task begins; "Sohbet modelim açılıyor" in the pill and in the written chat; 30 and 60 min of staying loaded.
- [ ] **Live tests of the screen marks** (never run): "numaraları göster" and "4'e tıkla" in a browser, Explorer and Settings, on two monitors with different scaling; a moved, closed or covered window, an elevated one and a password field; "bana göster: … nerede?"; the break reminder over a long sitting; the text of a copied and a dropped picture file.
- [ ] **Live tests of the updates** (never run; tray "Güncelleme…"): needs a release with tag `v{version}` and the file `Nyx-Setup-{version}-x64.exe`; `installer\build.ps1` makes the file, and there is no release yet. On the PC first: build it, install, start from the Start menu, install once more over it, uninstall with "Hayır" and see that the settings stay. Looking, loading with "Vazgeç", installing with Nyx closing, a no at Windows' question, and the automatic look telling of a version once. Until the installer is signed, Windows warns before it runs.
- [ ] **Live tests of the meeting notes** (never run; "toplantı notu başlat", "toplantı notunu bitir", tray "Toplantı notları"): an hour with several people on the laptop's microphone, how much whisper misses and what it makes up in silence; a command, a dictation, a Kübra sentence with her code and Nyx's own voice meanwhile, none of which may be in the transcript; a headset pulled out and put back, a game that takes the GPU (seda writes), sleep, Nyx ended from Task Manager and started again; the local summary of a long note, and with a game or a sentence said to Nyx in between; "Bulutta özetle" with Claude and Agy; the island's pill, copy, Markdown and delete, and a screen reader in the window. The computer's own sound is not heard yet.
- [ ] **Live tests of the screenshots** (never run): "ekran görüntüsü al" and Win+Alt+S, each pasted into Paint and a chat; the small picture on the island while Nyx speaks, with music, in a full-screen game and with the pointer resting on it; the control offered in Explorer, a browser, an Electron program and one run as administrator; a pin at 100, 150 % and on two monitors of different scale; a mosaic saved over the first file; twelve pins; a clipboard that another program holds open.
- [ ] **Live tests of the action wheel** (never run): Win+Alt+X on the desktop and over a borderless game; each slot; Esc and keys 1-8; focus going back to the game; exclusive full screen will minimise.

## Taken from Coucou (in order)
The full comparison is in [docs/coucou-karsilastirma.md](docs/coucou-karsilastirma.md).
- [x] Island motion: no flash when a change is cut short, speed kept when closing while opening, content that comes in one part after the other, one crescent that travels between the views, soft band changes, a slower pointer check while idle; the opening spring is to be judged on the PC.
- [ ] Coding agents: a jump to the window of a session, plans.
- [ ] Hub and dictation: hands-free dictation, choosing shortcuts.
- [x] Screenshots: on the clipboard, with a small picture on the island; a click pins it on the desktop at 1:1, where arrows, boxes and mosaics are drawn into the pixels; Win+Alt+S takes a framed part or the control under the pointer.
- [ ] New: GitHub news, the island's screen and closing time, a clock or quota on the closed island.
- [ ] The owner's decision: giving Nyx's memory to Claude Code (the notes would go to Anthropic).

## Waiting for the user
- [ ] Lantern: the Roblox recalibration.
- [ ] Delete the Qwen2.5-VL baseline (5.1 GB, only the Nyxfall bench uses it)?

## Desktop shortcuts (rule)
- `Desktop\Nyx.lnk` points to `C:\Projects\nyx\target\release\nyx.exe`. `Desktop\Lantern of Magic.lnk` points to `...\Lantern of Magic by GearTech\desktop\target\release\lantern.exe`.
- After each merge, rebuild the real release build with `cargo build --release` (the workspace's only two programs, `nyx.exe` and `nyxfall.exe`, land side by side) (Nyx starts `nyxfall.exe` from its own folder). The shortcut then opens the new version on its own, with no uninstall or reinstall.
- Build test and fake-light builds ONLY with `--target-dir target/test`. A build in `target/release` would overwrite the exe behind the shortcut with the fake version.
- While the app is open, Windows locks the exe. Close it before you build.

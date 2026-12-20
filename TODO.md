# Nyx: what is left

Last updated: 2026-12-19. `main` passes all checks: fmt, clippy `-D warnings`, `cargo test --workspace` (460 tests) and `cargo test-hub` (70).

## Done (on main)
- Light: Lantern's light code is moved into Nyx. The screen colour fix (OKLCh hue and GPU mip in linear light) is in.
- Skeleton:
  - the hub window and tray;
  - a single instance;
  - waiting while Lantern holds the light;
  - a one-time import of Lantern's settings.
- Command matching (`crates/intent`): 1032 Turkish phrases. The matcher handles negation and refuses "someone else's light". About 61 µs per match.
- Voice (`crates/voice`):
  - Vosk wake words "Nyx" and "Kubra", and the push-to-talk hotkey `Win+Alt+N`;
  - command speech recognition with whisper large-v3-turbo q8 on the GPU, and end of speech detected by Silero VAD (about 650 ms from end of speech to text);
  - falls back to Vosk.
- Island:
  - a layered window: a 120×6 notch, opened by hover dwell and springs (`Win+Alt+I` / `Esc`);
  - the 800×136 panel: media, calendar, system and volume;
  - the 400×42 music bar and the 340×34 peek pill;
  - the crescent-and-orbit mascot (idle, blink) and the new logo `nyx.ico`.
- Light reconnect fix: a saved light is dialled with its address type, looked for with a short background scan when Windows cannot find it, kept up with `MaintainConnection`; no more "Unut" before closing.
- Island polish: one accent, Geist fonts, fade-in content, 840×136 panel with a 64 px centre mascot (10 states), CPU/RAM/Disk rings that open a 204 px detail row, music notch 100×8 (album dot + 3 bars on the speaker peak), music bar 2.4 s on song start and pill 2 s on song change. Screenshots: `ISLAND_SHOTS=<dir> cargo test -p nyx --features fake-light --target-dir target/test island_shots`.

## In progress
- [ ] **Speech (`crates/tts`)**: work-in-progress commit on the `tts` branch, worktree `C:/Projects/nyx-wt/tts`.
  - Engine: audio.cpp v0.9.8 CUDA (`audiocpp_server.exe`), run as a child process on 127.0.0.1.
  - Voices:
    - "Nyx Doğal": a VoxCPM2 q8 clone of design B. This is the default; it is loaded on demand and unloaded after 2 min idle.
    - "Nyx Doğal (hafif)": VoxCPM2 q4.
    - "Ahenk".
    - "Nyx Hızlı": Pocket f_v01, 29 ms to first audio.
    - Pocket Kadın 1/2/3.
    - "Emel (çevrimiçi)".
    - Windows SAPI.
  - Modes: Otomatik, Kalite, Hızlı.
  - Text pipeline: Nyx → "Niks" (with suffixes), numbers and dates to words, I/İ, sentence queue, interrupt within 50 ms.
  - **Status:** the WIP commit `b592e95` (on base 9b667a1) changed only `crates/voice`:
    - new `job.rs` (a kill-on-close job object with a RAM limit; whisper uses it);
    - `model::ensure_all` now unpacks several archives;
    - `fetch`, `verify`, `run`, `system_tool` and `free_vram` are now pub.
    - `cargo build -p nyx-voice` passes. fmt, clippy and the tests have NOT been run.
    - **`crates/tts` itself is not written yet:** catalogue, mode/fallback choice, sidecar, the `tr_norm` port, WASAPI playback, asset management, SAPI.
  - **Findings:**
    - `audiocpp_server` runs without a config: `--model --family --model-id --task tts --mode streaming --backend cuda|cpu --port --no-ui`. `/health` returns `{"status":"ok"}`.
    - Audio arrives as chunked raw s16le with no sample-rate header: Pocket is 24 kHz, VoxCPM 48 kHz.
    - On an error the server returns 200 with 0 bytes, so an empty reply must count as an error.
    - Pocket does not support `speed`.
    - Edge Emel now needs a reverse-engineered Sec-MS-GEC token. That is fragile, so Emel may be dropped.
  - **Assets:**
    - Engine: GitHub `0xShug0/audio.cpp` v0.9.8.
      - `...-bin-windows-x64-cuda13.3.zip`: 286834632 bytes, sha 2cc90804…
      - `...-cudart-windows-x64-cuda13.3.zip`: 575457454 bytes, sha fafd520e…
    - VoxCPM q8: HF `audio-cpp/audio.cpp-gguf` `VoxCPM2-GGUF/voxcpm2-q8_0.gguf`, 2955007488 bytes, sha 8df1faf2…
    - Pocket TR: rebuild it with `audiocpp_gguf --family pocket_tts` from `wite-tech/pocket-tts-turkish`.
    - Female voices: wite-tech `voices/female_{1,2,3}.wav`.
    - Test cases: `sentences_r2.json` and `r3_pocket_prepared.json` in `notes\tts-scripts`.
  - To finish: write `crates/tts`, run the checks and live tests (time to first audio, RSS, that unloading frees memory), have it reviewed separately, then merge.
  - Assets are local only: `%LOCALAPPDATA%\GearTech\Nyx\tts-bench\` (engine, models, `refs\*.wav`). Normaliser source and all notes (moved out of the temp scratchpad): `%LOCALAPPDATA%\GearTech\Nyx\notes\` (`tts-scripts\tr_norm.py`, `mockup\`, `tts-samples\round3.html`, `island-v2-spec.md`, `asr-bakeoff.md`).

## Next
- Voice commands in the hub (v1): wake word, `Win+Alt+N` or a click on the centre mascot → whisper/Vosk → intent → action; "Dinliyorum…" pill and reply on the island; settings switch and model download; GPU off in games/fullscreen; Kübra runs nothing yet.
- `crates/mate` (`nyx-mate`): 32/64/128 pixel girl tiers, per-frame animator, Slint overlays (z, arcs, ring, `</>`, sparkles, !) and bubbles; no comments in this crate by the owner's rule. Shots: `MATE_SHOTS=<dir> cargo test -p nyx-mate --target-dir target/test mate_shots`. Sprite sources (Aseprite + Lua) are in the scratchpad only: move them to `%LOCALAPPDATA%\GearTech\Nyx\notes\mate-sprites\`.
- [ ] **Speech output**: TTS still missing (shortcut comment in `crates/hub/src/voice.rs`); the voice settings page has no voice picker yet.
  - Settings page:
    - voice picker, a "Dinle" preview, mode / speed / pitch;
    - model download buttons: whisper about 1.6 GB, TTS models, libvosk;
    - a hotkey setting.
  - Wake word or hotkey → command → intent → action → spoken reply.
  - The island mascot: Listening, Thinking and Speaking states, plus a "Dinliyorum…" pill. The mouth follows the speech envelope.
  - When a game or fullscreen app is in front, call `set_gpu(false)`: Pocket on CPU and Vosk.
- [ ] **Desktop mate window + skins** (decisions agreed 2026-12-19): a summoned mascot drops out of the notch with speech bubbles and goes back after 6 s idle; a 32×32 pixel-art anime girl skin (Aseprite) switchable in settings; new `crates/mate`.
- [ ] Island leftovers from the polish: GPU ring and temperature (no data source yet); follow a default speaker change without an error (IMMNotificationClient).
- [ ] **seda-v0.1** (sherpa-onnx, CPU, streaming) as the command fallback when the GPU is busy: 80 % intent accuracy against 57 % for Vosk. The model is already in `%LOCALAPPDATA%\GearTech\Nyx\models\seda-v0.1`.
- [ ] Look into why Vosk sometimes hears a different wake word (Nyx vs Kubra) on the same recording.
- [ ] **Commands and actions:** light, mode, scene, apps (Chrome, VS Code), YouTube search, media, volume.
- [ ] **LLM chain:**
  - a `llama-server` child process: Qwen2.5-1.5B with a grammar limited to allowed commands, loaded on demand and unloaded after 2 min idle;
  - then Groq (key in `.env`);
  - then Qwen3-4B when offline.
  - Try Qwen3.5-4B for Turkish tool calling.
- [ ] **Kubra:** a PowerShell policy limited to the `Lutheus Manage` folder, allowlisted verbs only, a 10 s countdown for shutdown/restart, and a spoken security code checked against a hash only, plus an audit log.
- [ ] **Approval screen in the island:** "İptal" is the default; hold 1.2 s to confirm; voice can only cancel; denied after 60 s.
- [ ] **Island leftovers:**
  - [x] the per-app volume sheet (WASAPI sessions), with each program's icon;
  - [x] the volume and light brightness HUD; the screen brightness command does not call
    `island::brightness` yet;
  - the accessibility tree;
  - [x] handling monitor and DPI changes, and other default speakers;
  - [x] progress seeking;
  - [x] the listening bars follow the microphone; the island and the desktop mate stay out of
    screen capture while a screen task runs. Needs a live test.
  - the thinking / sleeping / happy / error mascot states;
  - Geist fonts.
- [ ] OCR (in memory only) and clipboard history: 50 entries, with pause and exclusions.
- [ ] Spotify Web API: OAuth once, then playlists and playback.
- [ ] **Nyxfall** (a separate `nyxfall.exe`, the screen-clicking agent):
  - compare Holo2-4B with UI-TARS-1.5-7B; Holo2 needs an mmproj file;
  - load VRAM first; keep the model loaded 5 min after the last command; a "kapan" command unloads it.
  - Built and merged (`crates/nyxfall`, UI-TARS default, Holo2 when VRAM is short). Still to do:
    - [x] Started from Nyx by voice ("Nyx, ekranda …" / "bilgisayarda …"): `nyxfall.exe --nyx` as a child in a job, JSON lines over stdin/stdout; "dur" stops, "kapan" unloads, the model stays 5 min. Needs a live test.
    - [x] First live run failed (typed its own command line into the terminal): an `open` action (built-in apps and Start menu shortcuts only, shells refused), the console minimised before the first screenshot, no input into any console or terminal. Needs a live test.
    - [x] **Interface redesign:** the step and progress in the voice pill with "Esc ile durdur", the approval on the island's sheet ("EKRAN · ONAY"), a calm accent glow at the edges instead of the red frame. Needs a live look.
- [ ] Command log (transcript, chosen command, correction; never audio) that can be turned off and deleted. The correction is written from the Asistan page ("Düzelt", kept as `fixed`). Later, a LoRA fine-tune of a 1.5B model on it.
- [ ] Final full audit and benchmarks.

## Waiting for the user
- [ ] **Autostart switch:** the user must approve turning off Lantern's autostart and turning Nyx's on.
- [x] Lantern: the strobe confirmation policy. The user chose no prompt: strobes start at once, the flash limiter still applies to the software ones.
- [ ] Lantern: the Roblox recalibration.
- [ ] Disk cleanup: about 30 GB of old TTS test files (Python venvs) in `%LOCALAPPDATA%\GearTech\Nyx\tts-bench\`. Delete after the choice is final.

## Desktop shortcuts (rule)
- `Desktop\Nyx.lnk` points to `C:\Projects\nyx\target\release\nyx.exe`. `Desktop\Lantern of Magic.lnk` points to `...\Lantern of Magic by GearTech\desktop\target\release\lantern.exe`.
- After each merge, rebuild the real release build with `cargo build --release` (the workspace's only two programs, `nyx.exe` and `nyxfall.exe`, land side by side) (Nyx starts `nyxfall.exe` from its own folder). The shortcut then opens the new version on its own, with no uninstall or reinstall.
- Build test and fake-light builds ONLY with `--target-dir target/test`. A build in `target/release` would overwrite the exe behind the shortcut with the fake version.
- While the app is open, Windows locks the exe. Close it before you build.

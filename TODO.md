# Nyx: what is left

Last updated: 2026-12-19. `main` passes all checks: fmt, clippy `-D warnings`, `cargo test --workspace` (386 tests) and `cargo test-hub`.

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
  - To finish: complete the WIP, run the checks and live tests (time to first audio, RSS, that unloading frees memory), have it reviewed separately, then merge.
  - Assets are local only: `%LOCALAPPDATA%\GearTech\Nyx\tts-bench\` (engine, models, `refs\*.wav`). Normaliser source: `tr_norm.py` in the session scratchpad.

## Next
- [ ] **Wire voice and speech into the hub**
  - Settings page:
    - voice picker, a "Dinle" preview, mode / speed / pitch;
    - model download buttons: whisper about 1.6 GB, TTS models, libvosk;
    - a hotkey setting.
  - Wake word or hotkey → command → intent → action → spoken reply.
  - The island mascot: Listening, Thinking and Speaking states, plus a "Dinliyorum…" pill. The mouth follows the speech envelope.
  - When a game or fullscreen app is in front, call `set_gpu(false)`: Pocket on CPU and Vosk.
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
  - the per-app volume sheet (WASAPI sessions);
  - the volume and brightness HUD;
  - the accessibility tree;
  - handling monitor and DPI changes;
  - progress seeking;
  - the thinking / sleeping / happy / error mascot states;
  - Geist fonts.
- [ ] OCR (in memory only) and clipboard history: 50 entries, with pause and exclusions.
- [ ] Spotify Web API: OAuth once, then playlists and playback.
- [ ] **Nyxfall** (a separate `nyxfall.exe`, the screen-clicking agent):
  - compare Holo2-4B with UI-TARS-1.5-7B; Holo2 needs an mmproj file;
  - load VRAM first; keep the model loaded 5 min after the last command; a "kapan" command unloads it.
- [ ] Command log (transcript, chosen command, correction; never audio) that can be turned off and deleted. Later, a LoRA fine-tune of a 1.5B model on it.
- [ ] Final full audit and benchmarks.

## Waiting for the user
- [ ] **Autostart switch:** the user must approve turning off Lantern's autostart and turning Nyx's on.
- [ ] Lantern: the strobe confirmation policy and the Roblox recalibration.
- [ ] Disk cleanup: about 30 GB of old TTS test files (Python venvs) in `%LOCALAPPDATA%\GearTech\Nyx\tts-bench\`. Delete after the choice is final.

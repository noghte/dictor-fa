# دیکتور فارسی برای مک — Dictor-FA, Mac edition

<div dir="rtl">

دیکتهٔ فارسی کاملاً آفلاین برای مک‌های دارای تراشهٔ اپل، با رابط کاربری فارسی و راست‌به‌چپ.

### نصب روی مک

۱. در Terminal این دو فرمان را اجرا کنید:

</div>

```bash
git clone https://github.com/payman21/dictor-fa.git
bash dictor-fa/build-mac.sh
```

<div dir="rtl">

۲. فقط دسترسی میکروفون را بدهید. دیکته به دسترسی Accessibility یا System & App Protection Override نیازی ندارد.

۳. از منوی دیکتور «شروع دیکته» و سپس «پایان دیکته و کپی» را انتخاب کنید. متن را با ⌘V بچسبانید. در پنجرهٔ تنظیمات هم می‌توانید دکمهٔ «نگه دارید و صحبت کنید» را نگه دارید و پس از رها کردن، «کپی» را بزنید.

صدا و تاریخچهٔ دیکته روی دیسک ذخیره نمی‌شوند. متن کپی‌شده در کلیپ‌بورد می‌ماند.

اگر فایل dmg را از بخش Releases دریافت کرده‌اید، برنامه با حساب توسعه‌دهندهٔ اپل امضا نشده است. بار اول در System Settings → Privacy & Security گزینهٔ Open Anyway را بزنید.

### سازندگان

- برنامهٔ اصلی و نسخهٔ مک آن: [sefga/dictor-tinyasr](https://github.com/sefga/dictor-tinyasr) (Mikhail Sokolskii و همکاران TinyASR Desktop)
- سازگارسازی برای فارسی: [Nassami1/dictor-fa](https://github.com/Nassami1/dictor-fa)
- موتور و مدل تشخیص گفتار: [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr)
- رابط فارسی مک و رفع خطاهای ساخت: [payman21](https://github.com/payman21)

</div>

## Install on a Mac

Offline Persian dictation for Apple Silicon Macs, with a Persian right-to-left interface.

1. Run the two commands above in Terminal. The script installs Apple's Command Line Tools and Rust if they are missing.
2. Allow Microphone access. Dictation works without Accessibility or System & App Protection Override.
3. Choose **شروع دیکته** in the menu bar, speak, then choose **پایان دیکته و کپی**. Paste with Command-V. Alternatively, hold **نگه دارید و صحبت کنید** in Settings, release it, then click **کپی**.

This build keeps live dictation audio in memory and saves no transcript history. Copied text stays on the clipboard. If the input meter stays flat, check microphone permission and select a different input in Settings.

A downloaded `.dmg` is not notarized by Apple: on first launch, choose **Open Anyway** in System Settings → Privacy & Security.

## Credits

- Original app, including the macOS version: [sefga/dictor-tinyasr](https://github.com/sefga/dictor-tinyasr) (Mikhail Sokolskii and TinyASR Desktop Contributors)
- Persian adaptation: [Nassami1/dictor-fa](https://github.com/Nassami1/dictor-fa)
- Speech recognition engine and model: [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr)
- Persian Mac interface and build fixes: [payman21](https://github.com/payman21)

---

The rest of this page is the Windows documentation from Nassami1/dictor-fa. Its download links point to that project.

## Download and run

- **Setup installer (recommended):** [`dictor-fa-setup-0.3.1.exe`](https://github.com/Nassami1/dictor-fa/releases/latest/download/dictor-fa-setup-0.3.1.exe) — installs per user into `%LOCALAPPDATA%\Programs\dictor-fa`, **without administrator rights**. It creates a Start Menu shortcut, offers an optional Desktop shortcut and an optional autostart task. Because the build is unsigned, Windows SmartScreen may display a warning: choose **More info → Run anyway**.
- **Portable version:** [`dictor-fa.exe`](https://github.com/Nassami1/dictor-fa/releases/latest/download/dictor-fa.exe) — no installation, no DLL files, just run it. A mirror is available in this repository at [`dist/dictor-fa.exe`](dist/dictor-fa.exe).
- **macOS:** See [Install on a Mac](#install-on-a-mac).


نصب‌کننده‌ی ست‌آپ (توصیه‌شده): dictor-fa-setup-0.3.1.exe — برای هر کاربر در  بدون دسترسی مدیر، نصب می‌شود. این برنامه یک میانبر در منوی استارت ایجاد می‌کند، یک میانبر دسکتاپ اختیاری و یک وظیفه‌ی شروع خودکار اختیاری ارائه می‌دهد. از آنجایی که این نسخه امضا نشده است، Windows SmartScreen ممکن است هشداری را نمایش دهد: اطلاعات بیشتر → به هر حال اجرا را انتخاب کنید.

**Running the app:** after downloading, simply launch the executable. No dependencies need to be installed because the Windows build uses a static CRT and does not require `VCRUNTIME140.dll`. Settings and user data are stored in `%APPDATA%\TinyASR-FA`. If the legacy `TinyASR Desktop` folder exists, it is migrated automatically on first launch. The application does not write files next to the executable.

### Controls

| Action | Shortcut |
| :--- | :--- |
| Hold to talk, release to commit | **Hold Right-Ctrl** |
| Hands-free mode, toggled by a double tap | **Double-tap Left-Ctrl** |
| Fallback when Right-Ctrl is unavailable | **Ctrl+Win** |
| Cancel dictation | **Esc** |
| Dictate inside the app without a hotkey or tray icon | **Hold to Talk** button in the **DICTATE NOW** section of Settings |

Holding the key for less than 250 milliseconds is treated as an ordinary Ctrl tap and does not start dictation. While dictation is active, a floating pill appears near the cursor without taking focus. It shows a pulsing red dot, a live RMS waveform, an elapsed timer, the language, and partial live text. On release, the pill shows “Writing...” and the final beam-4 result is committed.

### Command line

```powershell
dictor-fa transcribe <file> [--lang fa|en|auto] [--srt]
```

This transcribes an audio file offline to standard output. Supported input includes WAV, MP3, M4A, Opus, Ogg Vorbis, FLAC, AIFF, CAF, MP4, and WebM. Use `--srt` for SubRip output with word-level timings. The default recognition language in Settings is **Auto (FA+EN)**.

---

## Features

- **Offline Persian-first recognition:** the embedded `en-fa` Zipformer2 model supports Persian, English, and automatic FA+EN selection with punctuation and capitalization.
- **Global push-to-talk:** hold Right-Ctrl anywhere to dictate; release to finalize and paste. Double-tap Left-Ctrl for hands-free dictation with a 15-minute cap, use Ctrl+Win as a fallback, and press Esc to cancel.
- **In-app DICTATE NOW box:** hold the on-screen button to record, watch partial results stream into the transcript box, then copy the beam-4 final text with **Copy** or clear it with **Clear**. This path does not require the global hotkey or tray icon.
- **Floating pill:** a Direct2D overlay with a 2 Hz pulsing red dot, live RMS waveform, partial transcript, elapsed timer, language tag, and an `Eco` badge on low-core systems. It hides automatically 600 ms after a successful commit. No-speech and error states use an amber notification.
- **Safe paste and clipboard restore:** before pasting, the current clipboard contents are captured and restored afterward, including images, files, HTML, and RTF. If pasting fails, the text remains available for manual copying.
- **Crash-resistant recordings:** audio is checkpointed to WAV while recording. If a checkpoint or recording write fails, dictation continues and storage falls back to `%TEMP%` where possible.
- **Independent of the main window:** the global keyboard hook is tied to the application lifetime, not to window visibility. Minimizing Settings to the tray does not pause interception. The tray tooltip shows the active hotkey and armed/paused state.
- **Per-user single instance:** the mutex and controller window class include a hash of the current user's SID, avoiding collisions with the upstream application or another elevation/session. A second launch focuses the existing instance instead of opening another one.
- **File transcription:** transcribe supported audio files from the GUI or command line, concurrently with live dictation, with optional SRT output.
- **Low-resource friendly:** decoder threads use `(cores - 1).clamp(1, 4)`, preserving at least one core for the operating system and audio capture. Systems with four or fewer logical cores use a lower-power mode while retaining full beam-4 finalization.

---

## Model and stack

| Component | Technology / model | Details |
| :--- | :--- | :--- |
| **Language and UI** | **Rust** + Win32 / Direct2D (Windows) | Native code only; no Electron, Node.js, Python, or third-party DLLs |
| **ASR engine** | **[`tinyasr`](https://github.com/dkaraush/tinyasr)** (`vendor/tinyasr/`, commit `074a3276`) | Pure Rust, zero dependencies, SIMD acceleration, streaming plus two-pass `beam = 4` finalization |
| **Acoustic model** | **`en-fa`** (`Zipformer2`, 60M parameters, `int4`) | About 28.7 MiB compressed; built-in punctuation and capitalization; trained primarily on YODAS v3 (`CC BY 3.0`) |
| **Voice activity detection** | **Silero VAD** (`silero_vad.onnx.gz`) | Removes silence and identifies utterance boundaries |
| **Audio capture** | **WASAPI** (`cpal`) + MMCSS `"Audio"` | Dedicated 16 kHz preprocessing thread and lock-free packet queue |
| **File decoding** | **Symphonia** + **`symphonia-opus`** | Pure Rust; no external FFmpeg installation required |

---

## Build from source

### Windows

Prerequisites: **Rust with the MSVC toolchain** and **Visual Studio Build Tools** including the Windows SDK. The `tinyasr` source and compressed models are already included in `assets/models/` and `vendor/tinyasr/`. To refresh them from upstream:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\fetch-models.ps1
cargo check --all-targets --locked --offline
cargo clippy --no-deps --all-targets --locked --offline -- -D warnings
cargo test --release --locked --offline
cargo build --release --locked --offline
```

The executable is produced at:

```text
target\release\dictor-fa.exe
```

To build the Inno Setup installer after building the executable and staging `dist\` (`dictor-fa.exe`, `LICENSE`, `NOTICE`, and `SHA256SUMS.txt`), install Inno Setup 6 and run:

```powershell
iscc installer\installer.iss
```

The generated installer is written to `installer\Output\`.

### macOS

To build and install on an Apple Silicon Mac, run `bash build-mac.sh`. To make a `.dmg`:

```bash
bash scripts/build-macos-app.sh --package
```

### CI

`.github/workflows/windows.yml` runs on pushes to `master` and on `v*` tags. It verifies the models, runs checks and Clippy, builds the static-CRT release executable, performs a silent-transcribe CLI smoke test, and uploads the executable. A separate installer job builds the per-user Inno Setup package. Tagged releases publish `dictor-fa.exe`, `dictor-fa-setup-<version>.exe`, `SHA256SUMS.txt`, `LICENSE`, and `NOTICE`.

---

## License and attribution

This project is licensed under the **GNU General Public License v3.0 or later** (`GPL-3.0-or-later`). See [`LICENSE`](LICENSE), [`NOTICE`](NOTICE), and [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md).

| Component | License | Source |
| :--- | :--- | :--- |
| **tinyasr + `en-fa.tzf.gz` model** | `GPL-3.0-or-later` | [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr) (commit `074a3276`); trained primarily on [ESPnet YODAS v3](https://huggingface.co/datasets/espnet/yodas3), `CC BY 3.0` |
| **Silero VAD (`silero_vad.onnx.gz`)** | `MIT` | [snakers4/silero-vad](https://github.com/snakers4/silero-vad) |
| **Symphonia / symphonia-opus** | `MPL-2.0` | [pdeljanov/Symphonia](https://github.com/pdeljanov/Symphonia) |
| **cpal, windows-rs, crossbeam-channel, serde, flate2, and others** | `Apache-2.0` / `MIT` / `BSD` / `ISC` / `Zlib` / `Unlicense` | Full inventory and license texts in [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md); exact versions are locked in `Cargo.lock` |

<p align="center">
  <img src="docs/media/clackit-icon.png" alt="CLACKit Icon" width="112" />
</p>

<h1 align="center">CLACKit</h1>

<p align="center">
  <strong>Standalone mechanical keyboard acoustic synthesizer for Windows, macOS, and Linux</strong>
</p>

<p align="center">
  <a href="https://www.jsxcreatives.com"><img src="docs/media/jsx-creatives-logo.png" alt="JSX Creatives" height="36" /></a>
</p>

<p align="center">
  <a href="https://github.com/jokwa135/clackit/releases/latest"><img src="https://img.shields.io/github/v/release/jokwa135/clackit?style=flat-square&color=111111" alt="Latest Release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue?style=flat-square" alt="MIT License" /></a>
  <a href="https://buymeacoffee.com/jokwa135"><img src="https://img.shields.io/badge/Buy_Me_a_Coffee-FFDD00?style=flat-square&logo=buymeacoffee&logoColor=black" alt="Buy Me a Coffee" /></a>
</p>

<p align="center">
  <img src="docs/media/clackit-screenshot.png" alt="CLACKit desktop app" width="460" />
</p>

**CLACKit** is a lightweight, standalone mechanical keyboard acoustic synthesizer for **Windows**, **macOS**, and **Linux**, built in Rust with 22 embedded remastered switch packs, mouse switch audio, custom sound import, low-latency polyphonic audio mixing, and a native hardware-inspired HyperGlass UI.

## Features

- **22 Remastered Switch Packs**: Acoustically shaped and embedded directly into the binary as compact `.hcp` containers (`C-MX Black/Blue/Brown/Red ABS & PBT`, `Alps Blue`, `Holy Panda`, `Alpaca Linear`, `EG Crystal Purple`, `EG Oreo`, `Gat Ink Black/Red`, `Gat Tealios`, `Model-M Spring`, `Box Navy`, `NK Cream`, `Topre Hybrid PBT`, `Topre Classic`, `Studio Joy`).
- **Mouse Switch Audio & Custom Sound Import**: Optional mechanical mouse-click packs (`MX Master`, `Rival 3`, `ASUS`) plus one-click `.wav`/`.mp3`/`.flac`/`.ogg` import into custom packs.
- **Low-Latency 32-Voice Audio Engine (`hc-audio`)**: Native WASAPI shared-mode mixer on Windows and CoreAudio/ALSA (`cpal`) on macOS & Linux, with equal-power QWERTY spatial panning, board acoustic mods (`Stock`, `Foam`, `Tape`, `Hollow`), stabilizer matching, per-strike pitch jitter, key-up release balance, global pitch tuning, and soft-clipping gain.
- **Tactile Hardware UI**: Native Direct3D 11 + Direct2D + DirectComposition HyperGlass on Windows and anti-aliased native windowing on macOS & Linux, featuring `60%`/`65%`/`75%`/`TKL`/`Full` layouts, 4 animated rotary knobs (`Volume`, `Stereo`, `Key-Up`, `Pitch`), switch-matched 3D backlit keycap icon, electric power-on current animation, and live dual-layer oscilloscope.
- **System-Wide Key Listening**: Low-level global keyboard hook (`WH_KEYBOARD_LL` on Windows, `CGEventTap` on macOS) with OS auto-repeat filtering, fullscreen auto-pause, and `Alt+Shift+K` (`Option+Shift+K` on macOS) quick toggle.

## Download & Install

### Package Managers (Recommended)

- **macOS (Homebrew):**
  ```bash
  brew install --cask --no-quarantine jokwa135/tap/clackit
  ```
- **Windows (Scoop):**
  ```powershell
  scoop bucket add jokwa135 https://github.com/jokwa135/scoop-bucket
  scoop install jokwa135/clackit
  ```

### Direct Installers

Grab the latest release from [GitHub Releases](https://github.com/jokwa135/clackit/releases):

- **Windows (x64)**: Run `CLACKit-*-windows-x64-setup.exe` (or use the portable `.zip`). A WinGet manifest is also in `installer/winget/jokwa135.CLACKit.yaml`.
- **macOS (Apple Silicon & Intel Universal)**: Open `CLACKit-*-macos-universal.dmg` and drag **CLACKit** into **Applications**. On macOS Sequoia (15+), click **Done** on the Gatekeeper prompt, open **System Settings -> Privacy & Security**, scroll down, and click **Open Anyway** (or install via Homebrew above). Grant Accessibility permission when prompted so global keystrokes trigger switch audio.
- **Linux (x64)**: Install `CLACKit-*-linux-x64.deb` (`sudo apt install ./CLACKit-*-linux-x64.deb`) or extract `CLACKit-*-linux-x64.tar.gz`.

## Building from Source

```bash
cargo build --release -p clackit
```

## License

MIT. Switch source recordings include MIT-licensed recordings from kbsim (Thomas Lai), Mechvibes (Hải Nguyễn), Type Joy (Web Dev Cody), and mouse switch recordings from Josh W. Comeau (Thockstar).

## Code Signing Policy

Free code signing for Windows releases is provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- **Maintainer / Approver:** Joshua Santillan (`jokwa135`)
- **Privacy:** CLACKit runs 100% locally and does not collect, store, or transmit any personal data, keystrokes, or telemetry over the network.

## Support

CLACKit is free and open-source, built by [JSX Creatives](https://www.jsxcreatives.com). If it helped you out, you can support development on [Buy Me a Coffee](https://buymeacoffee.com/jokwa135).


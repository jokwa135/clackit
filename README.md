# CLACKit

[![Buy Me a Coffee](https://img.shields.io/badge/Buy_Me_a_Coffee-FFDD00?style=flat-square&logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/jokwa135)

**CLACKit** is a lightweight, standalone mechanical keyboard acoustic synthesizer for **Windows**, **macOS**, and **Linux**, built in Rust with 22 embedded remastered switch packs, low-latency polyphonic audio mixing, and an animated hardware-inspired UI.

## Features

- **22 Remastered Switch Packs**: Acoustically shaped and embedded directly into the binary as compact `.hcp` containers (`C-MX Black/Blue/Brown/Red ABS & PBT`, `Alps Blue`, `Holy Panda`, `Alpaca Linear`, `EG Crystal Purple`, `EG Oreo`, `Gat Ink Black/Red`, `Gat Tealios`, `Model-M Spring`, `Box Navy`, `NK Cream`, `Topre Hybrid PBT`, `Topre Classic`, `Studio Joy`).
- **Low-Latency 32-Voice Audio Engine (`hc-audio`)**: Native WASAPI shared-mode mixer on Windows and CoreAudio/ALSA (`cpal`) on macOS & Linux, with equal-power QWERTY spatial panning, per-strike pitch jitter, key-up release balance, global pitch tuning, and soft-clipping gain.
- **Tactile Hardware UI**: Native Direct3D 11 + Direct2D + DirectComposition HyperGlass on Windows and anti-aliased native windowing on macOS & Linux — featuring a 61-key staggered ANSI 60% mechanical keyboard, 4 animated rotary knobs (`Volume`, `Stereo`, `Key-Up`, `Pitch`), switch-matched 3D backlit keycap icon, electric power-on current animation, and live dual-layer oscilloscope.
- **System-Wide Key Listening**: Low-level global keyboard hook (`WH_KEYBOARD_LL` on Windows, `CGEventTap` on macOS) with OS auto-repeat filtering and `Alt+Shift+K` (`Option+Shift+K` on macOS) quick toggle.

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

- **Windows (x64)**: Run `CLACKit-*-windows-x64-setup.exe` (or use the portable `.zip`). A ready-to-submit WinGet manifest is also in `installer/winget/jokwa135.CLACKit.yaml`.
- **macOS (Apple Silicon & Intel Universal)**: Open `CLACKit-*-macos-universal.dmg` and drag **CLACKit** into **Applications**. On macOS Sequoia (15+), click **Done** on the Gatekeeper prompt, open **System Settings → Privacy & Security**, scroll down, and click **Open Anyway** (or install via Homebrew above). Grant Accessibility permission when prompted so global keystrokes trigger switch audio.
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

CLACKit is free and open-source. If it helped you out, you can support development on [Buy Me a Coffee](https://buymeacoffee.com/jokwa135).


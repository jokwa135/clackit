<p align="center">
  <img src="docs/media/clackit-icon.png" alt="CLACKit Icon" width="112" />
</p>

<h1 align="center">CLACKit</h1>

<p align="center">
  <strong>Make any keyboard sound like a premium mechanical keyboard</strong>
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
  Love the <em>thock</em> of a great mechanical keyboard, but stuck typing on a laptop, a quiet office board, or a mushy membrane keyboard? CLACKit adds that satisfying sound to <strong>whatever keyboard you already have</strong> — no new hardware needed. Free and open-source for Windows, macOS, and Linux.
</p>

<p align="center">
  <a href="https://github.com/jokwa135/clackit/releases/latest"><strong>⬇ Download CLACKit — free</strong></a>
  &nbsp;·&nbsp;
  <a href="#download--install">Install options (Homebrew / Scoop / direct)</a>
</p>

<p align="center">
  <img src="docs/media/clackit-screenshot.png" alt="CLACKit desktop app" width="460" />
</p>

**Who it's for:** writers, coders, streamers, and anyone who types all day and wants it to *sound* good — on a laptop at a café, a quiet board at work, or in a recording where a real mechanical keyboard would be too loud (or too expensive) to use. Pick from 22 switch sounds, from deep thock to crisp click, and toggle it on or off anytime with `Alt+Shift+K`.

**CLACKit** is a lightweight, standalone mechanical keyboard acoustic synthesizer for **Windows**, **macOS**, and **Linux**, built in Rust with 22 embedded remastered switch packs, mouse switch audio, custom sound import, low-latency polyphonic audio mixing, and a native hardware-inspired UI with an optional HyperGlass look.

## Features

- **22 Remastered Switch Packs**: Acoustically shaped and embedded directly into the binary as compact `.hcp` containers (`C-MX Black/Blue/Brown/Red ABS & PBT`, `Alps Blue`, `Holy Panda`, `Alpaca Linear`, `EG Crystal Purple`, `EG Oreo`, `Gat Ink Black/Red`, `Gat Tealios`, `Model-M Spring`, `Box Navy`, `NK Cream`, `Topre Hybrid PBT`, `Topre Classic`, `Studio Joy`).
- **Mouse Switch Audio & Custom Sound Import**: Optional mechanical mouse-click packs (`MX Master`, `Rival 3`, `ASUS`) plus one-click `.wav`/`.mp3`/`.flac`/`.ogg` import into custom packs.
- **Low-Latency 32-Voice Audio Engine (`hc-audio`)**: Native WASAPI shared-mode mixer on Windows and CoreAudio/ALSA (`cpal`) on macOS & Linux, with equal-power QWERTY spatial panning, board acoustic mods (`Stock`, `Foam`, `Tape`, `Hollow`), stabilizer matching, per-strike pitch jitter, key-up release balance, global pitch tuning, and soft-clipping gain.
- **Tactile Hardware UI**: Native Direct3D 11 + Direct2D + DirectComposition on Windows, with an optional HyperGlass see-through window, and anti-aliased native windowing on macOS & Linux, featuring `60%`/`65%`/`75%`/`TKL`/`Full` layouts, 4 animated rotary knobs (`Volume`, `Stereo`, `Key-Up`, `Pitch`), switch-matched 3D backlit keycap icon, electric power-on current animation, and live dual-layer oscilloscope.
- **System-Wide Key Listening**: Low-level global keyboard hook (`WH_KEYBOARD_LL` on Windows, `CGEventTap` on macOS, XInput2 or `/dev/input` on Linux) with OS auto-repeat filtering, fullscreen auto-pause, and `Alt+Shift+K` (`Option+Shift+K` on macOS) quick toggle.

- **Everyday Comforts**: Optional live WPM readout, dark mode, minimize-to-tray, launch-at-startup (starts hidden in the tray), and settings that persist between sessions.
- **Plays Well With Your Setup**: Optional ISLEit Dynamic Island integration (live switch/volume card and toasts) and a local authenticated JSON-RPC control server for companion apps. 100% local — no keystrokes, telemetry, or personal data ever leave your machine.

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

- **Windows (x64)**: Run `CLACKit-*-windows-x64-setup.exe` (or use the portable `.zip`). WinGet manifests are also in `installer/winget`.
- **macOS (Apple Silicon & Intel Universal)**: Open `CLACKit-*-macos-universal.dmg` and drag **CLACKit** into **Applications**. On macOS Sequoia (15+), click **Done** on the Gatekeeper prompt, open **System Settings -> Privacy & Security**, scroll down, and click **Open Anyway** (or install via Homebrew above). When asked, turn on CLACKit under **Privacy & Security -> Input Monitoring** so it can hear your keys.
- **Linux (x64)**: Install `CLACKit-*-linux-x64.deb` (`sudo apt install ./CLACKit-*-linux-x64.deb`) or extract `CLACKit-*-linux-x64.tar.gz`. On X11 it works right away. Wayland does not let apps hear keys typed elsewhere, so run `sudo usermod -aG input $USER` and log in again (this lets your user's apps read all input devices).

### Screen recordings

With **Glass** turned on in Settings (Windows, off by default), the window is drawn from what is behind it, so CLACKit hides itself from screen capture and reappears while you take a screenshot. To show it in recordings or screen shares, start it with the environment variable `CLACKIT_REVEAL=1`.

## Building from Source

```bash
cargo build --release -p clackit
```

## License

MIT. The sound recordings come from [kbsim](https://github.com/tplai/kbsim) (Thomas Lai), [Mechvibes](https://github.com/hainguyents13/mechvibes) (Hải Nguyễn), [Type Joy](https://github.com/webdevcody/type-joy) (Web Dev Cody) and, for mouse clicks, [button-sounds](https://github.com/joshwcomeau/button-sounds) (Josh W. Comeau). Their licenses and the UI font's are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Code Signing Policy

Releases up to and including v1.1.2 are not signed yet. Once signing is active, free code signing for Windows releases is provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

- **Maintainer / Approver:** Joshua Santillan (`jokwa135`)
- **Privacy:** CLACKit runs 100% locally and does not collect, store, or transmit any personal data, keystrokes, or telemetry over the network.

## Support

CLACKit is free and open-source, built by [JSX Creatives](https://www.jsxcreatives.com). If it helped you out, you can support development on [Buy Me a Coffee](https://buymeacoffee.com/jokwa135).


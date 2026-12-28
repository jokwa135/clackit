<p align="center">
  <img src="docs/media/clackit-icon.png" alt="CLACKit Icon" width="112" />
</p>

<h1 align="center">CLACKit</h1>

<p align="center">
  <strong>Tactile mechanical keyboard acoustics, native GPU hardware UI &amp; ISLEit live companion for Windows, macOS, and Linux</strong>
</p>

<p align="center">
  <a href="https://www.jsxcreatives.com"><img src="docs/media/jsx-creatives-logo.png" alt="JSX Creatives" height="36" /></a>
</p>

<p align="center">
  <a href="https://github.com/jokwa135/clackit/releases/latest"><img src="https://img.shields.io/github/v/release/jokwa135/clackit?style=flat-square&color=111111" alt="Latest Release" /></a>
  <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-0078D6?style=flat-square" alt="Windows | macOS | Linux" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue?style=flat-square" alt="MIT License" /></a>
  <a href="https://buymeacoffee.com/jokwa135"><img src="https://img.shields.io/badge/Buy_Me_a_Coffee-FFDD00?style=flat-square&logo=buymeacoffee&logoColor=black" alt="Buy Me a Coffee" /></a>
</p>

<p align="center">
  <img src="docs/media/clackit-screenshot.png" alt="CLACKit Main View" width="466" />
</p>

**CLACKit** turns any laptop or desktop keyboard into a custom-tuned mechanical board. Built in native Rust with 22 embedded remastered switch packs, a low-latency 32-voice spatial audio engine, acoustic board mods, mouse switch audio, one-click custom sound synthesis, and seamless **ISLEit** Dynamic Island integration. [Download the latest release](https://github.com/jokwa135/clackit/releases/latest) and start typing in seconds.

## More Views

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/media/clackit-settings.png" alt="CLACKit Settings Overlay" /><br />
      <sub>Settings</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/media/clackit-about.png" alt="CLACKit About View" /><br />
      <sub>About</sub>
    </td>
  </tr>
</table>

## Highlights

- **22 Embedded Remastered Switch Packs**: Acoustically shaped `.hcp` containers baked directly into the binary with zero external runtime files (`C-MX Black/Blue/Brown/Red ABS & PBT`, `Alps Blue`, `Holy Panda`, `Alpaca Linear`, `EG Crystal Purple`, `EG Oreo`, `Gat Ink Black/Red`, `Gat Tealios`, `Model-M Spring`, `Box Navy`, `NK Cream`, `Topre Hybrid PBT`, `Topre Classic`, `Studio Joy`).
- **Low-Latency 32-Voice Spatial Engine (`hc-audio`)**: Native WASAPI shared-mode mixing on Windows and CoreAudio/ALSA (`cpal`) on macOS & Linux, with equal-power QWERTY stereo panning, board acoustic DSP (`Stock`, `Foam`, `Tape`, `Hollow`), stabilizer mix-and-match, per-strike pitch jitter, key-up release balance, global pitch tuning, and soft-clipping gain.
- **Tactile Hardware UI**: Native Direct3D 11 + Direct2D + DirectComposition on Windows (with optional HyperGlass see-through mode) and crisp anti-aliased rendering on macOS & Linux, featuring embedded **GoldmanUI** typography, `60%`/`65%`/`75%`/`TKL`/`Full` layouts, 4 rotary knobs (`Volume`, `Stereo`, `Key-Up`, `Pitch`), switch-matched 3D backlit keycap icon, and a live stereo oscilloscope.
- **Mouse Switch Audio & Custom Pack Synthesizer**: Optional real mechanical mouse clicks (`MX Master`, `Rival 3`, `ASUS`) plus one-click `.wav`/`.mp3`/`.flac`/`.ogg` import that derives a full multi-zone keyboard pack (rows, stabilizers, and key-ups) from a single sample, alongside Mechvibes folder support.
- **System-Wide Key Listening**: Global low-level input hooks (`WH_KEYBOARD_LL` on Windows, `CGEventTap` on macOS, XInput2 or `/dev/input` on Linux) with OS auto-repeat filtering, fullscreen auto-pause, and `Alt+Shift+K` (`Opt+Shift+K` on macOS) quick mute toggle.

## ISLEit Integration

When [ISLEit](https://github.com/jokwa135/isleit) is running on Windows, CLACKit connects automatically over ISLEit's local authenticated JSON-RPC 2.0 bridge (`%LOCALAPPDATA%\ISLEit\rpc.json`) with zero configuration:

- **Auto-Registered Plugin**: Registers via `isleit.registerPlugin` and maintains `%LOCALAPPDATA%\ISLEit\plugins\clackit.json` so CLACKit appears automatically in ISLEit's Add-ons list.
- **Live Typing & Switch Card**: Pushes live switch pack, board mod, mute state, and active typing WPM updates via `isleit.pushWidget` on a throttled background worker.
- **Dynamic Island Toasts**: Fires crisp toast notifications (`isleit.toast`) when switching packs or toggling mute, and cleans up its card on exit (`isleit.removeWidget`).
- **Zero Overhead When Absent**: All RPC calls run off the UI thread with strict 250ms timeouts and stay completely silent when ISLEit is not installed.

- **Everyday Comforts**: Optional live WPM readout, dark mode, minimize-to-tray, launch-at-startup (starts hidden in the tray), and settings that persist between sessions.
- **Plays Well With Your Setup**: Optional ISLEit Dynamic Island integration (live switch/volume card and toasts) and a local authenticated JSON-RPC control server for companion apps. 100% local — no keystrokes, telemetry, or personal data ever leave your machine.

## Download & Install

### Package Managers (Recommended)

- **macOS (Homebrew)**:
  ```bash
  brew install --cask --no-quarantine jokwa135/tap/clackit
  ```
- **Windows (Scoop)**:
  ```powershell
  scoop bucket add jokwa135 https://github.com/jokwa135/scoop-bucket
  scoop install jokwa135/clackit
  ```

### Direct Installers

Grab the latest release from [GitHub Releases](https://github.com/jokwa135/clackit/releases/latest):

- **Windows (x64)**: Run `CLACKit-1.1.3-windows-x64-setup.exe` or extract `CLACKit-1.1.3-windows-x64-portable.zip`. WinGet manifests are in `installer/winget`.
- **macOS (Apple Silicon & Intel Universal)**: Open `CLACKit-1.1.3-macos-universal.dmg` and drag **CLACKit** into **Applications**. On macOS Sequoia (15+), click **Done** on the Gatekeeper prompt, open **System Settings -> Privacy & Security**, scroll down, and click **Open Anyway** (or install via Homebrew above). Grant **Input Monitoring** when prompted so CLACKit can hear your keys.
- **Linux (x64)**: Install `CLACKit-1.1.3-linux-x64.deb` (`sudo apt install ./CLACKit-1.1.3-linux-x64.deb`) or extract `CLACKit-1.1.3-linux-x64.tar.gz`. Works immediately on X11; on Wayland, add your user to the `input` group (`sudo usermod -aG input $USER`) and log back in.

> **Screen recordings**: With **Glass** enabled in Settings on Windows (off by default), CLACKit excludes itself from desktop capture and automatically reveals during screenshots. To keep it visible in screen recordings, launch with `CLACKIT_REVEAL=1`.

## Building & Testing

```powershell
cargo test --workspace
cargo build --release -p clackit
```

## License

MIT. Sound recordings come from [kbsim](https://github.com/tplai/kbsim) (Thomas Lai), [Mechvibes](https://github.com/hainguyents13/mechvibes) (Hải Nguyễn), [Type Joy](https://github.com/webdevcody/type-joy) (Web Dev Cody), and [button-sounds](https://github.com/joshwcomeau/button-sounds) (Josh W. Comeau). Full third-party and font licenses are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

**Code Signing Policy**: Releases up to and including v1.1.3 are unsigned. Once signing is active, free code signing for Windows releases is provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/). CLACKit runs 100% locally and never collects or transmits keystrokes or telemetry.

## Support

CLACKit is free and open-source, built by [JSX Creatives](https://www.jsxcreatives.com). If it helped you out, you can support development on [Buy Me a Coffee](https://buymeacoffee.com/jokwa135).

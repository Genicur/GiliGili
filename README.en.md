<p align="center">
  <img src="./assets/brand/logo.svg" alt="GiliGili logo" width="104">
</p>

<h1 align="center">GiliGili</h1>

<p align="center"><a href="README.md">简体中文</a> · English</p>

<p align="center">A lightweight, open-source third-party Bilibili client built with Rust.</p>

<p align="center">macOS · Windows · Linux · Android</p>

<p align="center">
  <a href="https://giligili.wenmou.top/">Website</a> ·
  <a href="https://giligili.wenmou.top/#playground">Interactive demo</a> ·
  <a href="#installation">Download and install</a> ·
  <a href="https://github.com/mengdehong/GiliGili/releases">GitHub Releases</a> ·
  <a href="#benchmarks">Benchmarks</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshot/overview-dark.webp">
    <img src="docs/screenshot/overview-light.webp" alt="GiliGili in theater mode on desktop, recommendations on an Android phone, and video with comments side by side on a tablet" width="84%">
  </picture>
</p>

<details>
<summary>Desktop screenshots</summary>

<p align="center">
  <a href="docs/screenshot/overview.webp">
    <img src="docs/screenshot/overview.webp" alt="GiliGili desktop home screen, appearance settings, standard playback, and theater mode" width="88%">
  </a>
</p>

</details>

<details>
<summary>Android phones and tablets</summary>

<p align="center">
  <a href="docs/screenshot/android.webp">
    <img src="docs/screenshot/android.webp" alt="Recommendations, anime, and video details on a phone, with video and comments side by side on a tablet" width="88%">
  </a>
</p>

</details>

<details>
<summary>Watch Bilibili in the terminal</summary>

<p align="center">
  <a href="docs/screenshot/tui-demo.webp">
    <img src="docs/screenshot/tui-demo.webp" alt="Using gili tui to browse rankings, play a video, and switch to theater mode with the keyboard" width="88%">
  </a>
</p>

</details>

## Benchmarks

<p align="center">
  <a href="docs/screenshot/benchmark.png">
    <img src="docs/screenshot/benchmark.png" alt="macOS performance comparison of GiliGili, the official Bilibili app, PiliPlus, and Bilibili in Chrome" width="42.295%" align="top">
  </a>
  <a href="docs/android/screenshot/benchmark.png">
    <img src="docs/android/screenshot/benchmark.png" alt="Android performance comparison of GiliGili, the official Bilibili app, and PiliPlus" width="47.705%" align="top">
  </a>
</p>

<p align="center">
  <sub>Results vary by device, operating system, and playback conditions. Click either chart to enlarge it.</sub><br>
  <a href="docs/BENCHMARK.md">macOS test details</a> ·
  <a href="docs/android/BENCHMARK.md">Android test details</a>
</p>

## Installation

Choose one installation method for your operating system. For manual installation, download the package from the [website](https://giligili.wenmou.top/#download) or [GitHub Releases](https://github.com/mengdehong/GiliGili/releases).

### macOS (Apple silicon and Intel)

**Manual installation (DMG)**

Choose `giligili-macos-arm64.dmg` for Apple silicon or `giligili-macos-x64.dmg` for Intel Macs. Open the disk image and drag `GiliGili.app` into Applications.

**Homebrew**

Run the following command in Terminal. Homebrew selects the right version for your Mac.

```sh
brew install --cask mengdehong/tap/giligili
```

**First launch**

Open GiliGili from Applications. Apple has not notarized the current build. If [macOS blocks the app](https://support.apple.com/en-us/102445) on first launch, verify the download source and file integrity before running these commands in Terminal. The first command removes the quarantine attribute from the app bundle and its contents.

```sh
xattr -dr com.apple.quarantine "/Applications/GiliGili.app"
open "/Applications/GiliGili.app"
```

### Windows (x64 and ARM64)

Install from the [Microsoft Store](https://apps.microsoft.com/detail/9nwjwfppwdzq) or run `winget install 9NWJWFPPWDZQ`.

For a manual installation, download and run `giligili-windows-x64.exe` or `giligili-windows-arm64.exe`. The standalone installer is unsigned, so your browser may block the download. Select **Keep** only if you trust the file.

### Linux (x86-64 and ARM64)

- Flatpak (x86-64)
```sh
flatpak install --user --from https://download.giligili.wenmou.top/flatpak/top.wenmou.giligili.flatpakref
```
- AppImage (on ARM64, use `giligili-linux-arm64.AppImage` in both commands)
```sh
chmod +x ./giligili-linux-x64.AppImage
./giligili-linux-x64.AppImage
```

### Arch Linux

Choose one of the following AUR packages. These examples use `paru`.

- Install the prebuilt [giligili-bin](https://aur.archlinux.org/packages/giligili-bin) package with `paru -S giligili-bin`.
- Build [giligili](https://aur.archlinux.org/packages/giligili) from source with `paru -S giligili`.

### Android (ARM64)

Download and install `giligili-android.apk`. The same APK works on phones and tablets.

### Launch from a terminal (optional)

After installing the desktop app, open a new terminal and run `gili` or `giligili` to launch it. Run `gili tui` for the terminal interface. For Flatpak, see the command below.

- **Homebrew, Microsoft Store, and AUR** register both commands automatically.
- **Standalone Windows installer** — Leave the option to add GiliGili to your user PATH checked.
- **DMG and AppImage** — Open GiliGili and enable **终端命令** under **设置 → 系统 → 通用 → 窗口与系统** ([macOS screenshot](docs/screenshot/terminal-commands.webp)). If your shell cannot find the commands, add `export PATH="$HOME/.local/bin:$PATH"` to your shell configuration (such as `~/.zshrc`) and open a new terminal.
- **Flatpak** — Run `flatpak run top.wenmou.giligili` to launch the app.

## Disclaimer and license

GiliGili is an independent client developed as a personal project for learning, research, and testing. It is unaffiliated with Bilibili. Before using it, please review and follow the [Bilibili User Agreement](https://www.bilibili.com/blackboard/account-useragreement.html), other platform rules, and applicable laws and regulations. Do not scrape platform data in bulk without permission.

- **Access** — GiliGili respects the permissions Bilibili returns for playback and download requests. It provides no way to bypass paywalls, membership requirements, or regional restrictions.
- **Content rights** — Rights to videos, live streams, danmaku, and other content remain with their respective owners. Unless you have additional permission, use downloaded or cached content only for personal, noncommercial purposes and do not repost or share it publicly.
- **Risks** — Using a third-party client may trigger platform safeguards that limit features or restrict your account. Please consider these risks. You are responsible for how you use the client and the consequences of your actions.

GiliGili is provided as is, without warranty, under the [MIT License](LICENSE). This license covers the software only and grants no rights to Bilibili content.

## Acknowledgments

Heartfelt thanks to the authors and contributors of the following open-source projects.

- [PiliPlus](https://github.com/bggRGjQaUbCoE/PiliPlus)
- [GPUI](https://gpui.rs/)
- [GPUI Kit](https://github.com/longbridge/gpui-kit)
- [NSH](https://github.com/longbridge/nsh)
- [libmpv](https://github.com/mpv-player/mpv)
- [FFmpeg](https://ffmpeg.org/)
- [Media3](https://github.com/androidx/media)
- [Anime4K](https://github.com/bloc97/Anime4K)
- [ArtCNN](https://github.com/Artoriuz/ArtCNN)
- [FSRCNNX](https://github.com/igv/FSRCNN-TensorFlow)
- [AMD FidelityFX](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK)
- [material-colors](https://github.com/Aiving/material-colors)
- [Iconoir](https://github.com/iconoir-icons/iconoir)
- All other open-source projects that GiliGili relies on

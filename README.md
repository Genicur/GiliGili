<p align="center">
  <img src="./assets/brand/logo.svg" alt="GiliGili logo" width="104">
</p>

<h1 align="center">GiliGili</h1>

<p align="center">简体中文 · <a href="README.en.md">English</a></p>

<p align="center">轻量、开源的第三方哔哩哔哩客户端，使用 Rust 构建。</p>

<p align="center">macOS · Windows · Linux · Android · TUI · Web</p>

<p align="center">
  <a href="https://giligili.wenmou.top/">官网</a> ·
  <a href="https://giligili.wenmou.top/#playground">在线体验</a> ·
  <a href="#安装">下载与安装</a> ·
  <a href="https://github.com/mengdehong/GiliGili/releases">GitHub Releases</a> ·
  <a href="#性能实测">性能实测</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshot/overview-dark.webp">
    <img src="docs/screenshot/overview-light.webp" alt="GiliGili 桌面端影院模式、Android 手机推荐页和平板播放与评论分屏" width="84%">
  </picture>
</p>

<details>
<summary>桌面端截图</summary>

<p align="center">
  <a href="docs/screenshot/overview.webp">
    <img src="docs/screenshot/overview.webp" alt="GiliGili 桌面端首页、外观设置、标准播放和影院模式" width="88%">
  </a>
</p>

</details>

<details>
<summary>Android 手机与平板</summary>

<p align="center">
  <a href="docs/screenshot/android.webp">
    <img src="docs/screenshot/android.webp" alt="手机上的推荐、番剧和视频详情，以及平板上的视频与评论分栏" width="88%">
  </a>
</p>

</details>

<details>
<summary>TUI</summary>

<p align="center">
  <a href="docs/screenshot/tui-demo.webp">
    <img src="docs/screenshot/tui-demo.webp" alt="运行 gili tui，用键盘浏览排行榜、播放视频并切换到影院模式" width="88%">
  </a>
</p>

</details>

## 性能实测

<p align="center">
  <a href="docs/screenshot/benchmark.png">
    <img src="docs/screenshot/benchmark.png" alt="macOS 上 GiliGili、哔哩哔哩官方客户端、PiliPlus 和 Chrome 网页端的性能对比" width="42.295%" align="top">
  </a>
  <a href="docs/android/screenshot/benchmark.png">
    <img src="docs/android/screenshot/benchmark.png" alt="Android 上 GiliGili、哔哩哔哩官方客户端和 PiliPlus 的性能对比" width="47.705%" align="top">
  </a>
</p>

<p align="center">
  <sub>实际表现因设备、系统和播放环境而异。点击图片可查看大图。</sub><br>
  <a href="docs/BENCHMARK.md">macOS 测试详情</a> ·
  <a href="docs/android/BENCHMARK.md">Android 测试详情</a>
</p>

## 安装

按操作系统选择一种安装方式。手动安装时，可从[官网](https://giligili.wenmou.top/#download)或 [GitHub Releases](https://github.com/mengdehong/GiliGili/releases) 下载安装包。

- macOS
  - **手动安装（DMG）**<br>
    Apple 芯片选择 `giligili-macos-arm64.dmg`，Intel 芯片选择 `giligili-macos-x64.dmg`。打开 DMG，将 `GiliGili.app` 拖到「应用程序」。
  - **通过 Homebrew 安装**
    ```sh
    brew install --cask mengdehong/tap/giligili
    ```
  - **首次打开后**：在「应用程序」中打开 GiliGili。没签名，如果要用，在终端运行以下命令，移除整个应用包的下载隔离属性。
    ```sh
    xattr -dr com.apple.quarantine "/Applications/GiliGili.app"
    open "/Applications/GiliGili.app"
    ```
- Windows（x64、ARM64）
  - 从 [Microsoft Store](https://apps.microsoft.com/detail/9nwjwfppwdzq) 安装 GiliGili，或运行 `winget install 9NWJWFPPWDZQ`。
  - 也可以下载并运行 `giligili-windows-x64.exe` 或 `giligili-windows-arm64.exe`。
  - 直接下载的安装包未签名，浏览器可能拦截下载。请仅在确认文件可信后选择「保留」。
- Linux（x86-64、ARM64）
  - Flatpak（x86-64）
  ```sh
  flatpak install --user --from https://download.giligili.wenmou.top/flatpak/top.wenmou.giligili.flatpakref
  ```
  - AppImage（ARM64 用户将文件名改为 `giligili-linux-arm64.AppImage`）
  ```sh
  chmod +x ./giligili-linux-x64.AppImage
  ./giligili-linux-x64.AppImage
  ```
- Arch Linux
  - 从 AUR 安装预编译版 [giligili-bin](https://aur.archlinux.org/packages/giligili-bin)，例如运行 `paru -S giligili-bin`。
  - 如需从源码构建，安装 [giligili](https://aur.archlinux.org/packages/giligili)，例如运行 `paru -S giligili`。
- Android（ARM64）
  - 手机和平板共用同一个安装包，下载并安装 `giligili-android.apk`。

## 声明

GiliGili 是出于个人兴趣开发的第三方客户端，供学习、研究和测试使用，与哔哩哔哩官方无隶属关系。使用前请阅读并遵守[哔哩哔哩用户使用协议](https://www.bilibili.com/blackboard/account-useragreement.html)、其他平台规则及适用法律法规。

- **访问权限**：GiliGili 根据哔哩哔哩返回的权限信息处理播放和下载请求，不提供绕过付费、会员或地区限制的功能。
- **内容版权**：视频、直播、弹幕等内容的相关权利归各自的权利人所有。除非另获授权，下载或缓存的内容仅供个人非商业使用，请勿转载或公开传播。

GiliGili 按 [MIT 许可证](LICENSE) 以现状提供，不附带任何担保。该许可证仅适用于软件，不授予平台内容的使用权。

## 致谢

衷心感谢以下开源项目的作者和贡献者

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
- 本项目所依赖的其他开源项目

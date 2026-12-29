<p align="center">
  <img src="./assets/brand/logo.svg" alt="GiliGili logo" width="128">
</p>

<h1 align="center">GiliGili</h1>

<p align="center">简体中文 · <a href="README.en.md">English</a></p>

<p align="center">用 Rust 和 GPUI 构建的开源第三方哔哩哔哩客户端，支持 macOS、Windows 和 Linux。</p>

<p align="center">
  <a href="https://giligili.wenmou.top/">官网</a> ·
  <a href="#安装">下载与安装</a> ·
  <a href="https://github.com/mengdehong/GiliGili/releases">GitHub Releases</a> ·
  <a href="docs/BENCHMARK.md">性能实测</a>
</p>

[![GiliGili 首页、外观设置、标准播放和影院模式](docs/screenshot/overview.webp)](docs/screenshot/overview.webp)

## 安装

从[官网](https://giligili.wenmou.top/#download)或 [GitHub Releases](https://github.com/mengdehong/GiliGili/releases) 下载适合你设备的安装包。

### macOS

Apple 芯片请选择 `giligili-macos-arm64.dmg`，Intel 芯片请选择 `giligili-macos-x64.dmg`。打开磁盘映像，将 `GiliGili.app` 拖到「应用程序」。

当前安装包未经 Apple 公证。如果首次打开时 [macOS 拦截了应用](https://support.apple.com/zh-cn/102445)，请先核实下载来源和文件完整性。确认可信后，可在终端运行以下命令。第一条命令会移除整个应用包的下载隔离属性。

```sh
xattr -dr com.apple.quarantine "/Applications/GiliGili.app"
open "/Applications/GiliGili.app"
```

### Windows

推荐从 [Microsoft Store](https://apps.microsoft.com/detail/9nwjwfppwdzq) 安装，也可以运行 `winget install 9NWJWFPPWDZQ`。

手动安装时，下载并运行 `giligili-windows-x64.exe` 或 `giligili-windows-arm64.exe`。直接下载的安装包未签名，浏览器可能拦截下载。请仅在确认文件可信后选择「保留」。

### Linux

**Flatpak（x64）**

```sh
flatpak install --user --from https://download.giligili.wenmou.top/flatpak/top.wenmou.giligili.flatpakref
```

**AppImage**

在下载目录运行以下命令。ARM64 用户请将两处文件名改为 `giligili-linux-arm64.AppImage`。

```sh
chmod +x ./giligili-linux-x64.AppImage
./giligili-linux-x64.AppImage
```

### Arch Linux

通过 AUR 安装，以下命令以 `paru` 为例。

- 运行 `paru -S giligili-bin` 安装预编译版 [giligili-bin](https://aur.archlinux.org/packages/giligili-bin)。
- 运行 `paru -S giligili` 从源码构建并安装 [giligili](https://aur.archlinux.org/packages/giligili)。

## 声明

GiliGili 是出于个人兴趣开发的第三方哔哩哔哩客户端，供学习、研究和测试使用。使用时请遵守适用法律和平台规则。[哔哩哔哩用户使用协议](https://www.bilibili.com/blackboard/account-useragreement.html)

客户端展示的视频、直播、弹幕等内容的相关权利归各自的权利人所有。软件按 [MIT 许可证](LICENSE) 提供。

## 致谢

- [PiliPlus](https://github.com/bggRGjQaUbCoE/PiliPlus)
- [GPUI](https://gpui.rs/)
- [GPUI Kit](https://github.com/longbridge/gpui-kit)
- [libmpv](https://github.com/mpv-player/mpv)
- [Iconoir](https://github.com/iconoir-icons/iconoir)

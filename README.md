<p align="center">
  <a href="https://farpane.wapenshaw.dev"><img src="docs/images/icon.png" width="144" alt="Farpane's icon, a sunset over a lake"></a>
</p>

<h1 align="center">Farpane</h1>

<p align="center">
  Your Mac, in a window on your Windows or Linux PC.<br>
  Nothing to install on the Mac, and no account to create.
</p>

<p align="center">
  <a href="https://farpane.wapenshaw.dev"><img src="https://img.shields.io/badge/Website-d9622b?style=for-the-badge" alt="Website"></a>
  <a href="https://farpane.wapenshaw.dev/windows"><img src="https://img.shields.io/badge/Windows-0067c0?style=for-the-badge&amp;logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCIgZmlsbD0iI2ZmZiI%2BPHBhdGggZD0iTTIgMmg5LjV2OS41SDJ6TTEyLjUgMkgyMnY5LjVoLTkuNXpNMiAxMi41aDkuNVYyMkgyek0xMi41IDEyLjVIMjJWMjJoLTkuNXoiLz48L3N2Zz4%3D" alt="Farpane for Windows"></a>
  <a href="https://farpane.wapenshaw.dev/linux"><img src="https://img.shields.io/badge/Linux-333333?style=for-the-badge&amp;logo=linux&amp;logoColor=white" alt="Farpane for Linux"></a>
  <a href="https://farpane.wapenshaw.dev/guide"><img src="https://img.shields.io/badge/User_guide-555555?style=for-the-badge" alt="User guide"></a>
</p>

<p align="center">
  <a href="https://github.com/wapenshaw/farpane/releases/latest"><img src="https://img.shields.io/github/v/release/wapenshaw/farpane?label=release" alt="Latest release"></a>
  <a href="https://github.com/wapenshaw/farpane/actions/workflows/ci.yml"><img src="https://github.com/wapenshaw/farpane/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT License"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/made_with-Rust-b7410e?logo=rust" alt="Made with Rust"></a>
</p>

<p align="center">
  <img src="docs/images/start.webp" width="860" alt="Farpane's start window with two saved Macs, the screens of the first one and a Connect button">
</p>

macOS already knows how to share its screen. Farpane uses exactly that, so you turn on one switch on the Mac and open it from your PC like any other window. The connection goes straight from one computer to the other.

## Features

**Picture and sound**

- Smooth video, up to 60 fps at 4K on a Windows PC with a good graphics card
- Small text that stays sharp, also from Retina screens
- The Mac's sound on your PC
- Quality that is chosen for you, or by you: Smooth, Standard, or Exact, where every pixel is as it is on the Mac
- Less data when the connection gets slow, and a limit that you can set yourself

**Screens and windows**

- Any of the Mac's monitors, and you can switch while connected
- A virtual screen that grows and shrinks with your window
- Several Macs at once, each in its own window
- Full screen with a small bar that gets out of the way
- Zoom from 50% to 200%, or simply fit the window
- Always on top, on Windows

**Keyboard, mouse and touchpad**

- The shortcuts you know: Ctrl+C copies, Ctrl+V pastes, and in full screen Alt+Tab goes to the Mac
- The Mac's own key layout, if your fingers prefer that
- Accents and other keyboard layouts
- Smooth touchpad scrolling, and pinch to zoom
- Mission Control, Spotlight, Force Quit and Lock Screen from a menu

**Moving things across**

- Drag files and folders from one computer to the other
- Copy text both ways, and pictures too (on Linux, pictures only go to the Mac)
- Take a screenshot of the Mac with one click

**Connecting**

- Finds the Macs on your network
- Remembers each Mac with its own settings, so you are back in one click
- Connects again by itself when the network drops out
- A connection check that shows which step fails

**Privacy**

- Every session is encrypted, and your password is never sent to the Mac
- Farpane only signs in to a Mac that proves it knows your account
- Passwords are kept only if you ask, in Windows Credential Manager or your Linux keyring
- The clipboard is not shared until you turn it on
- View only shows the screen without sending a single click or key
- It can lock the Mac when you disconnect
- No tracking, and the logs stay on your computer ([privacy](docs/PRIVACY.md))

<p align="center">
  <img src="docs/images/virtual-screen.webp" width="49%" alt="A virtual screen is chosen instead of the Mac's own monitors, with a few common sizes below it">
  <img src="docs/images/settings-light.webp" width="49%" alt="All settings of a Mac on one page, in the light look">
</p>
<p align="center">
  <img src="docs/images/session-settings.webp" width="860" alt="A Mac's desktop in a Farpane window, with the bar at the top and the settings that can be changed while connected">
</p>
<p align="center">
  <sub>The Mac's desktop in this last picture is a drawing.</sub>
</p>

## Download

Get it from [farpane.wapenshaw.dev](https://farpane.wapenshaw.dev/#download) or the [latest release](https://github.com/wapenshaw/farpane/releases/latest):

- **Windows 11:** the `.exe` installs it. The portable `.zip` runs without installing and keeps its settings in its own folder.
- **Debian 13, Ubuntu 26.04, Linux Mint 27 and Pop!_OS 26.04:** the `.deb`.
- **Fedora 45:** the `.rpm`.
- **Any of these Linux systems, without installing:** the `.AppImage`.
- **Any Linux system with Flatpak:** the `.flatpak`.

**Updates:** Farpane tells you when there is a new version. If you installed it on Windows with the `.exe`, or use the `.AppImage`, it can then update itself. For the `.deb`, `.rpm`, `.flatpak` and portable `.zip`, download the new file from the same place, because your system's own updates don't include Farpane.

Windows is where Farpane is most complete. The Linux version is younger, so expect a few rough edges.

> [!NOTE]
> **Windows may show a blue "Windows protected your PC" screen.** That is SmartScreen. It warns about new apps until enough people have downloaded them, [even when they are signed](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation). If you got the file from one of these two pages, choose **More info**, then **Run anyway**.

## Get your Mac ready

1. On the Mac, open **System Settings → General → Sharing** and turn on **Screen Sharing**.
2. Click the small **i** beside it, choose **Only these users**, and add your own account.
3. In Farpane, let **Find Macs** look for it, or press **Add a Mac** and type its name or address. Sign in with your Mac account, pick a screen and press **Connect**.

You need a Mac with Apple silicon. Farpane is tested with macOS 27, and 15 and 26 should work too. If yours doesn't, please [open an issue](https://github.com/wapenshaw/farpane/issues).

Away from home, use a VPN such as Tailscale or WireGuard. Please don't open the Mac's port 5900 to the internet. If a firewall is in the way, Farpane needs TCP port 5900, and UDP ports 5900 to 5902 for smooth video and sound.

**Two shortcuts worth knowing:** Ctrl+Alt+Enter switches full screen, and Ctrl+Alt+Home brings up the bar. The [user guide](docs/GUIDE.md) has the others, and what to try when something does not work.

## Take part

Bug reports, ideas and pull requests are welcome. [Building Farpane](docs/BUILDING.md) gets you started, and it comes with a pretend Mac, so you don't need a real one to try a change. If you wonder how it all works, the [architecture](docs/ARCHITECTURE.md) tells the whole story.

- [Contributing](CONTRIBUTING.md) and the [code of conduct](CODE_OF_CONDUCT.md)
- [Report a bug or suggest something](https://github.com/wapenshaw/farpane/issues)
- [Report a security problem](SECURITY.md) in private
- [What changed](CHANGELOG.md) in each version
- [What is planned](docs/BACKLOG.md), and what was left out

## License

Farpane is free and open source under the [MIT License](LICENSE). Work from other projects in it is listed in the [third-party notices](THIRD_PARTY_NOTICES.md).

Made by [wapenshaw.dev](https://wapenshaw.dev).

<sub>Farpane is an independent project and is not affiliated with Apple. Mac, macOS and Screen Sharing are Apple's.</sub>

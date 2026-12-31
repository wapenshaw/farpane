# Building Farpane

You need [Rust](https://rustup.rs) 1.100 or newer, and what your system builds windows with:

- **Windows:** Microsoft's C++ Build Tools with the Windows SDK.
- **Linux:** the development packages for Wayland and X11. On Debian and Ubuntu:

  ```sh
  sudo apt-get install --no-install-recommends build-essential pkg-config clang cmake \
    libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libx11-xcb-dev \
    libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcb-xkb-dev \
    libfontconfig-dev libfreetype-dev libvulkan-dev libssl-dev libasound2-dev libdbus-1-dev \
    libva2 libva-drm2
  ```

Then build and start it:

```sh
cargo run --release --locked -p farpane
```

This gives you the Standard and Exact pictures. Smooth and the sound also need FFmpeg.

## FFmpeg

Farpane uses its own small build of FFmpeg. These scripts make it, both in Docker, and the command is at the top of each:

- Windows: [installer/windows/ffmpeg.sh](../installer/windows/ffmpeg.sh)
- Linux: [installer/linux/ffmpeg.sh](../installer/linux/ffmpeg.sh)

Put the libraries in a folder named `ffmpeg` beside the program. A debug build also takes them from the folder that `FARPANE_FFMPEG` names.

## Try Farpane without a Mac

`fake-mac` pretends to be a Mac. It prints its address, user and password. Start it first, and then Farpane with a folder of its own:

```sh
cargo run -p fake-mac -- --rate 30
cargo run -p farpane -- --folder <empty folder>
```

Smooth also needs `--video <HEVC file>` on the pretend Mac, and FFmpeg for Farpane.

A debug build ends at once if it is started without `--folder`, or with the folder of an installed Farpane. This protects your own saved Macs and passwords while you develop. Do not set `FARPANE_REAL_SETTINGS=1`, which turns that protection off, in a script or a test.

To click and type in a window by script and to take pictures of it on Windows, use [tools/try-window.ps1](../tools/try-window.ps1). It accepts only saved Macs whose ID starts with `try-` and addresses on the same computer, and it sets `FARPANE_ONLY_HERE=1`, with which Farpane contacts nothing beyond that computer.

## Build the installers

- **Windows:** [installer/build.ps1](../installer/build.ps1) makes the installer and the portable zip, with FFmpeg's source beside them. It needs Inno Setup 7 and the FFmpeg from above. `-Test` makes "Farpane Test", which installs beside a real Farpane.
- **Microsoft Store:** [installer/store.ps1](../installer/store.ps1) makes the package for the Store out of the files that `build.ps1` left. [MICROSOFT_STORE.md](MICROSOFT_STORE.md) has the rest.
- **Linux:** [installer/linux/build.sh](../installer/linux/build.sh) makes the AppImage, the .deb, the .rpm and the .flatpak in Docker. The command is at its top.

To try the package without the Store, turn on Windows' Developer Mode, build the app with `cargo build`, and register the trial, "Farpane Try". It is a development build with a folder of its own:

```powershell
installer\store.ps1 -Try
Add-AppxPackage -Register target\installer\store\AppxManifest.xml
Get-AppxPackage Farpane.Try | Remove-AppxPackage   # takes it and its folder away again
```

For `tools/try-window.ps1`, its `-Program` is `%LOCALAPPDATA%\Microsoft\WindowsApps\<package family name>\farpane.exe`. Started by the path of its own file it is outside the package, and ends.

## Releases and test builds

GitHub builds both, with [release.yml](../.github/workflows/release.yml). [SPEC.md](SPEC.md#versions-and-releases) has the rules.

**A test build** lets somebody try a branch without a release. It takes about an hour and gives a pre-release such as `test-12`:

```sh
gh workflow run release.yml --ref <branch> -f test=true
gh release delete test-12 --cleanup-tag   # when nobody needs it any more
```

**A release** is made by merging release-please's pull request. If a step fails, the draft stays. This builds its files again and publishes it:

```sh
gh workflow run release.yml -f tag=v1.0.1
```

Without a tag and without `test`, the same command builds and signs everything and releases nothing. The files are then in the run.

**To sign**, the environment `windows-signing` of the repository needs three values, and may be used by the branch `main` only:

| Name | Kind | Value |
|---|---|---|
| `CERTUM_EMAIL` | Secret | The email of the SimplySign account |
| `CERTUM_OTP_URI` | Secret | The whole `otpauth://totp/…` address in the account's QR code |
| `CERTUM_CERT_SHA1` | Variable | The certificate's SHA-1 thumbprint, 40 digits without spaces. A renewed certificate has a new one |

The first two together can sign as Farpane. If they leak, get a new QR code from Certum and have the certificate revoked.

**To sign updates**, the environment `update-signing` needs the secret `FARPANE_UPDATE_KEY`, for the branch `main` only. It is the private Ed25519 key as PEM, and its public half is in `crates/farpane/src/update/key.txt`. Keep a copy of it outside GitHub: without it no copy of Farpane that is out can be updated any more. If it leaks, a new key goes into a release that is still signed with the old one.

**The website** needs the secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`. **winget** needs `WINGET_TOKEN`, and **the Microsoft Store** the four `PARTNER_CENTER_` secrets. Without those the workflow leaves both out. The first version goes to both by hand, to winget with `komac new Wapenshaw.Farpane`.

[CONTRIBUTING.md](../CONTRIBUTING.md) says how to check a change and submit it.

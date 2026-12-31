# Third-party notices for Farpane on Linux

This file goes into the AppImage, the .deb, the .rpm and the .flatpak as `NOTICES-LINUX.md`, beside `THIRD_PARTY_NOTICES.md`, and says what the Linux program has that the Windows one has not. Of that other file, the parts on Geist, zDesk, OpenScreens and rootshell-vnc hold here too. Its parts on GPUI's Direct3D renderer, on FFmpeg, on libvpl and on the GCC and MinGW-w64 runtime libraries are about the Windows program only: the Linux program has neither that renderer nor those libraries.

These files are in `usr/share/doc/farpane`, inside the AppImage or on the system. The paths below are those in the AppImage. In the packages, what is in `usr/bin/ffmpeg` there is in `/usr/lib/farpane/ffmpeg`, or in `/app/lib/farpane/ffmpeg` in the Flatpak, and they have neither libxkbcommon nor libxcb-xkb nor the AppImage runtime, which have their own parts below.

Every Rust crate that `farpane` links is in `licenses/CRATES.txt` in that folder, with its version, its license and the texts its package ships. `installer/licenses.ps1` writes it for each build, with `-Target x86_64-unknown-linux-gnu`, and the build fails for a license that is not permissive unless `installer/licenses-accepted.txt` accepts it.

## FFmpeg

- Source: https://github.com/FFmpeg/FFmpeg
- Version: 9.1, commit `e31618adba855f74c5b838f156cfddf3b76d10f9`, the same as in the Windows program
- Built by: `installer/linux/ffmpeg.sh`, on Debian 13, with only the decoders that Farpane uses. `usr/bin/ffmpeg/CONFIGURATION.txt` has the options
- Used in: `libavcodec.so.63`, `libavutil.so.61` and `libswresample.so.7` in `usr/bin/ffmpeg`, which Farpane loads when Smooth or the Mac's sound needs them. They are not in this repository
- Changed: nothing
- License: GNU Lesser General Public License 2.1 or later, in `usr/bin/ffmpeg/COPYING.LGPLv2.1`. It is not built with `--enable-gpl`, `--enable-nonfree` or `--enable-version3`
- Its exact source: `usr/share/doc/farpane/source` has the archive that the libraries were built from, the script that built them, and `SOURCES.txt` with the checksums. With these the libraries can be built again, and others put in their place: Farpane loads whatever has these names in the `ffmpeg` folder beside it. On a system that lacks libxkbcommon-x11 that is the `ffmpeg` folder in one of `usr/lib/farpane-fallback/run-*`, so a library is replaced there too

## nv-codec-headers

- Source: https://github.com/FFmpeg/nv-codec-headers
- Version: tag `n13.0.19.1`, commit `88fee5c37318c991a8762d423530f91681e32e3a`
- Used in: FFmpeg's libraries above, which are built with these headers to reach NVIDIA's decoder. NVIDIA's own libraries are the system's, and are in none of them
- Changed: nothing
- License: MIT License, in `usr/bin/ffmpeg/nv-codec-headers-LICENSE.txt`. The archive is beside FFmpeg's

## libxkbcommon

- Source: https://github.com/xkbcommon/libxkbcommon, as Debian 13 packages it (`libxkbcommon0` and `libxkbcommon-x11-0`, 1.7.0-2)
- Used in: `libxkbcommon.so.0` and `libxkbcommon-x11.so.0` in `usr/lib/farpane-fallback/libs`, for the keyboard. Farpane uses the system's own, and these only on a system that lacks `libxkbcommon-x11.so.0`. Then both come from here, as they must be of one version
- Changed: in `libxkbcommon-x11.so.0` the RUNPATH was set to `$ORIGIN`, so that it finds the copy of libxcb-xkb beside it
- License: MIT License and others of its kind, in `usr/share/doc/farpane/licenses/libxkbcommon-COPYING.txt`

## libxcb-xkb

- Source: https://gitlab.freedesktop.org/xorg/lib/libxcb, as Debian 13 packages it (`libxcb-xkb1`, 1.17.0-2+b1)
- Used in: `libxcb-xkb.so.1` in `usr/lib/farpane-fallback/libs`, which `libxkbcommon-x11.so.0` needs. Farpane uses the system's own, and this only on a system that lacks it
- Changed: nothing
- License: MIT License, in X11's wording, in `usr/share/doc/farpane/licenses/libxcb-COPYING.txt`

## The AppImage runtime

- Source: https://github.com/AppImage/type2-runtime
- Used in: the first part of the AppImage file, which opens the rest and starts Farpane
- Changed: nothing
- License: MIT License. The runtime has these libraries linked into it, each under its own license: squashfuse (BSD 2-Clause), libfuse (LGPL 2.1), zstd (BSD 3-Clause), zlib (zlib License), mimalloc (MIT) and musl (MIT). Their texts and versions are in `usr/share/doc/farpane/licenses/runtime`. `usr/share/doc/farpane/source/runtime` has the runtime's source, with the scripts that build it, and libfuse's

## From the system

Farpane loads these when they are there, and neither the AppImage nor a package has any of them: the graphics drivers and Vulkan, Wayland's and X11's libraries, ALSA (`libasound.so.2`) for sound, NVIDIA's decoder (`libnvcuvid.so.1`), and libva (`libva.so.2` and `libva-drm.so.2`, which FFmpeg's libraries need to load) with the drivers that it loads.

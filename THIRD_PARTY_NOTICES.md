# Third-party notices

Farpane's Rust code includes work from the projects below. The ported code is used under the MIT License, and the copy of GPUI's renderer under the Apache License 2.0.

The installed program has a `licenses` folder beside this file, with the texts named below. Every Rust crate that `farpane.exe` links is in `licenses\CRATES.txt`, with its version, its license and the texts its package ships. Eleven packages ship none. For nine of them `installer\license-texts` has the files of the revision that the package was made from. `seahash` got its license file only later, and that one is used. `mac` has none at all, so it comes with the plain Apache License 2.0, which its `Cargo.toml` names. A build fails if one of these files is not the one that was looked at. `installer\licenses.ps1` writes it for each build, and the build fails for a license that is not permissive unless `installer\licenses-accepted.txt` accepts it.

## GPUI

- Source: https://github.com/zed-industries/gpui
- Version: `gpui_renderer_d3d11` 0.3.0 from crates.io
- Used in: `vendor/gpui_renderer_d3d11/`
- Changed: `src/directx_renderer.rs` puts GPUI's content on the upper of a window's two layers. `src/shaders.hlsl` dithers soft shadows
- License: Apache License 2.0, in `licenses\GPUI-renderer-LICENSE-APACHE.txt` (the repository's `vendor/gpui_renderer_d3d11/LICENSE-APACHE`). GPUI's own crates are in `licenses\CRATES.txt`

## Geist

- Source: https://github.com/vercel/geist-font
- Version: 1.800
- Used in: `crates/farpane/fonts/`, which goes into the program
- Changed: nothing
- Copyright: 2026 The Geist Project Authors, as in `licenses\Geist-OFL.txt`
- License: SIL Open Font License 1.1, in `licenses\Geist-OFL.txt`

## FFmpeg

This section and the four after it are about `avcodec-63.dll`, `avutil-61.dll` and `swresample-7.dll` in the `ffmpeg` folder beside Farpane, which Farpane loads when Smooth or the Mac's sound needs them. They are not in this repository. The license files named are in that folder.

- Source: https://github.com/FFmpeg/FFmpeg
- Version: 9.1, commit `e31618adba855f74c5b838f156cfddf3b76d10f9`
- Built by: `installer/windows/ffmpeg.sh`, cross-compiled on Debian 13, with only the decoders and hardware decoding that Farpane uses. `ffmpeg\CONFIGURATION.txt` has the options
- Changed: nothing
- License: GNU Lesser General Public License 2.1 or later, in `COPYING.LGPLv2.1`. It is not built with `--enable-gpl`, `--enable-nonfree` or `--enable-version3`
- Its exact source: `Farpane-<version>-ffmpeg-source.zip`, offered in the same place as the installer, and for the copy from the Microsoft Store on the [release page](https://github.com/wapenshaw/farpane/releases). It has the archives that the DLLs were built from, the scripts that built them, and `SOURCES.txt` with the checksums. With these the DLLs can be built again, and others put in their place: Farpane loads whatever has these names in the `ffmpeg` folder beside it. Windows lets nobody change the files of the copy from the Microsoft Store, so use the installed or the portable one for that

## nv-codec-headers

- Source: https://github.com/FFmpeg/nv-codec-headers
- Version: `n13.0.19.1`
- Used in: compiled into the FFmpeg DLLs. The archive is in the source zip
- License: MIT, in `nv-codec-headers-LICENSE.txt`

## Intel Video Processing Library (libvpl)

- Source: https://github.com/intel/libvpl
- Version: 2.18.0
- Used in: linked into the FFmpeg DLLs, for decoding with Intel's Quick Sync. The archive is in the source zip
- Changed: nothing
- License: MIT, in `libvpl-LICENSE.txt`

## GCC runtime libraries

- Source: https://gcc.gnu.org, as Debian 13 packages it for MinGW-w64. `SOURCES.txt` in the source zip names the packages and their versions
- Used in: parts of libstdc++ and libgcc, which libvpl needs, are linked into avcodec-63.dll and avutil-61.dll. All three DLLs have GCC's startup code and a little of libgcc
- Changed: nothing
- License: GNU General Public License 3.0, in `GPL-3.0.txt`, with the GCC Runtime Library Exception 3.1, in `gcc-runtime-COPYRIGHT.txt`. One file, the demangler of C++ names (`cp-demangle.c` of libiberty), is under GPL 2.0 or later instead, with unlimited permission to link its compiled form into other programs
- Notices: parts of libstdc++'s containers and algorithms, its lists and trees among them, also carry the two below

```
Copyright (c) 1996
Copyright (c) 1996,1997
Copyright (c) 1996-1997
Copyright (c) 1996-1998
Copyright (c) 1996-1999
Copyright (c) 1997
Copyright (c) 1997-1999
Copyright (c) 1998
Silicon Graphics Computer Systems, Inc.

Permission to use, copy, modify, distribute and sell this software
and its documentation for any purpose is hereby granted without fee,
provided that the above copyright notice appear in all copies and
that both that copyright notice and this permission notice appear
in supporting documentation.  Silicon Graphics makes no
representations about the suitability of this software for any
purpose.  It is provided "as is" without express or implied warranty.


Copyright (c) 1994
Hewlett-Packard Company

Permission to use, copy, modify, distribute and sell this software
and its documentation for any purpose is hereby granted without fee,
provided that the above copyright notice appear in all copies and
that both that copyright notice and this permission notice appear
in supporting documentation.  Hewlett-Packard Company makes no
representations about the suitability of this software for any
purpose.  It is provided "as is" without express or implied warranty.
```

## MinGW-w64 runtime

- Source: https://www.mingw-w64.org, as Debian 13 packages it. `SOURCES.txt` in the source zip names the package and its version
- Used in: the startup code of the three DLLs, some functions for mathematics, text and time, and the stubs through which they call Windows. winpthreads is not among them
- Changed: nothing
- License: Zope Public License 2.1 for most files, and many are in the public domain. The conversion of numbers to and from text is gdtoa, under Lucent's permissive notice and its author's. The texts are in `mingw-w64-runtime-COPYRIGHT.txt`, which is Debian's list for the whole package. It also names files under the GPL and the LGPL, and none of those is compiled into the DLLs
- Headers: the Direct3D and DXVA headers that the DLLs are compiled with come from Wine and are under the LGPL 2.1 or later. The DLLs take declarations, constants, data layouts and one-line macros that call Direct3D from them, and none of their functions. The license's text is in `COPYING.LGPLv2.1`

## zDesk

- Source: https://github.com/andrewtheguy/zdesk
- Revision: `15280874c2c6`
- Used in: `crates/farpane-protocol/src/record.rs`, `crates/farpane-protocol/src/messages.rs`, `crates/farpane-protocol/src/adaptive.rs`, `crates/farpane-protocol/src/media/`
- Ported from: `src/vnc_record.rs`, `src/vnc_apple.rs`, `src/vnc.rs`, `src/vnc_apple_media.rs`, `src/aac_eld.rs`, `frontend/wasm/apple-adaptive/src/decoder.rs`

MIT License

Copyright (c) 2026 Andrew Chen

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## OpenScreens

- Source: https://github.com/burakgon/OpenScreens
- Revision: release 1.6.5, `0b51e6e46652`, the last one under the MIT License
- Used in: `crates/farpane-protocol/src/media/references.rs`
- Ported from: `HEVCReferenceTracker.swift`

MIT License

Copyright (c) 2026 Burak Goncu

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## OrchardScreen

- Source: https://github.com/shenxianovo/OrchardScreen
- Revision: `f14eef37f0123e48ab86b2ff03f634cd3047710c`
- Used in: `crates/farpane-probe/src/gate_g.rs`, which also tries the way it asks for the pointer's shape. No code is copied
- From: `RfbSession.Reader.cs`

MIT License

Copyright (c) 2026 shenxianovo

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## rootshell-vnc

- Source: https://github.com/kitknox/rootshell-vnc
- Revision: v0.1.15, as imported by OpenScreens commit `57bfd37`. The files after `and` below are from `3d960bc74ea3429cd0d536eddd0bdbd21dfd39e3`
- Used in: `crates/farpane-protocol/src/groups.rs`, `crates/farpane-protocol/src/srp.rs`, `crates/farpane-protocol/src/signin.rs`, `crates/farpane-probe/tests/`, `crates/farpane-protocol/src/files.rs`, `crates/farpane-session/src/session/files/`
- Ported from: `AppleSRPClient.swift`, `AppleSRPBuffer.swift`, `AppleSRPAuthenticator.swift`, `MacAuthenticator.swift`, `AppleSRPAuthenticatorTests.swift`, `AppleSRPTestServer.swift`, and `AppleFileTransferProtocol.swift`, `AppleFileTransferProtocolTests.swift`, `VNCFileTransfers.swift`

MIT License

Copyright (c) 2026 Rootshell LLC, Kit Knox

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

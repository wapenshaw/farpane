# Other projects that were looked at

Farpane's knowledge of Apple's Screen Sharing started from reading other programs that use it. This file covers the three that its code and design refer to most, zDesk, rootshell-vnc and OpenScreens, and one that has nothing to do with Macs. It says what was learned from each, and what may be used of them.

It is background, and nothing here is a requirement. [SPEC.md](SPEC.md) says what Farpane does, and [TESTING.md](TESTING.md) says what was seen on a real Mac. A statement of another project is a claim to check until a test has confirmed it.

[THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md) has the copyright notice of every project whose code is in Farpane, and goes out with every installer, as the licenses require. A comment at the top of a ported source file names where it came from.

## The projects

| Project | License | Looked at | What it was used for | Limits |
| --- | --- | --- | --- | --- |
| [zDesk](https://github.com/andrewtheguy/zdesk) and its [protocol notes](https://github.com/andrewtheguy/zdesk/blob/15280874c2c6/docs/apple-vnc-889.md) | MIT | `15280874c2c6` | Code for the encrypted records, displays, input, clipboard and Apple's video. The field layout of the SRP sign-in comes from the notes, and passed Gate A on a real Mac | A gateway for the browser, written in Rust. Mostly measured on virtual machines with macOS 26. It signs in with type 30 only, so it has no code for SRP |
| [rootshell-vnc](https://github.com/kitknox/rootshell-vnc) | MIT | v0.1.15, and `c1ee708b7132` | Code for SRP, the sign-in and the transfer of files. OpenScreens is built on it | Swift. Its newer revisions were not compared with v0.1.15. Its layout of the sign-in fields was not tried on a real Mac |
| [OpenScreens](https://github.com/burakgon/OpenScreens) | GPL-3.0-or-later. MIT up to release 1.6.5 | `6c2f03c`, and release 1.6.5 | Code for tracking the pictures that others refer to, from release 1.6.5. How sessions, media and recovery behave, and how to measure them | Swift. Mostly observed on one Mac with macOS 27.2 that was connected to itself |
| [Argus](https://github.com/Ray-lea/Argus) | AGPL-3.0 | December 2026 | How a program made with GPUI updates itself. No code was taken | A task manager for Windows. It has nothing to do with Macs |

## What may be used of them

Farpane is under the MIT license, and that sets the limits.

- **MIT code may be ported.** The contributor records the project, revision and license, and adds its notice to [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md).
- **GPL and AGPL code may not be copied or translated.** What such a program does may be described, and Farpane's own code for it is then written from the description and from tests on a real Mac.
- **AGPL code is best not read at all** by whoever works on the same part of Farpane.

The license of OpenScreens changed after release 1.6.5. Its code may be ported as it was in that release. Whatever was added or fixed later may not.

## Where they disagreed

The reference Mac or a gate settled each question. [TESTING.md](TESTING.md#2-the-protocol-on-a-real-mac) describes the gates.

| Question | OpenScreens | zDesk | How it was settled |
| --- | --- | --- | --- |
| Can Standard and Exact be encrypted? | Leaves picture and clipboard in the clear, and says in its `SECURITY.md` why that is a risk | Always turns on Apple's record encryption with `SetEncryption` (`0x12`) | Gate A: Exact can be encrypted. Farpane has no session without encryption |
| Does the Mac send a new keyframe after loss? | Saw none, and no resent packets | A request gets one, if it carries the viewer's negotiated sender ID and comes at least 1 s after the last keyframe. Acknowledged pictures allow a smaller refresh. No resends | Gate E agreed with zDesk |
| What is the audio format? | Plays it as AAC-ELD with SBR | Measured AAC-ELD without SBR (`F8 E6 50 00`), 48 kHz stereo, frames of 480 samples | Gate D agreed with zDesk |
| How should updates arrive in Exact? | Requests each one and gets about 50 pieces a second | Has the Mac push changes with `AutoFrameBufferUpdate` at interval 0 | Gate B found no meaningful difference on a fast network. Farpane has the Mac push |
| When may a virtual screen be requested? | Only after the first video arrives. Asking before `SetEncodings` caused black screens | Asks for a standard-size one first, then the real size once media is answered | Farpane asks for a screen of standard size before it sends its media encodings, and for the real size once the Mac has accepted the offer. That works on the reference Mac |
| When is a network too bad for Smooth? | Waits for 20% loss or a rate below 20 Mbit/s | Not compared | In Gate E the picture froze at 1% loss, and healthy H.264 needed 13.5 Mbit/s. Farpane therefore offers Standard much sooner |

## What others saw and Farpane has not confirmed

Some of these are the reason for a rule or for an item of the [backlog](BACKLOG.md).

| Seen by | What | What Farpane does with it |
| --- | --- | --- |
| zDesk | Overlapping requests for displays crashed the Mac's capture service, and once logged out the person at the Mac | Only one display change or media offer is open at a time |
| zDesk | The Mac takes the first lossless encoding of the list that it knows, which was Zlib | Exact offers Raw and Zlib |
| zDesk | Pushed updates work better than requests when the network or the decoder is slow | Farpane uses pushes. The slow cases were not measured |
| zDesk | H.264 needed half as much data as HEVC for a small animation, and as much for a moving picture | Smooth stays on HEVC, which recovers better from loss |
| zDesk | Some Macs that belong to a directory do not offer the protected sign-in, depending on a setting | N8, not tested |
| zDesk | Sign-in types 31 and 32 ask to observe and to control while **Anyone may request permission to control screen** is on ([notes](https://github.com/andrewtheguy/zdesk/blob/0f4d6d8f3c4861e2a5e09c00c89221536e7c0ca2/docs/apple-vnc-889.md)). This was read from Apple's programs and not seen on the wire | N5, not built |
| OpenScreens | Without flag `0x40` in the first message after sign-in, the Mac shows the active user's screen at once | Farpane always sets the flag. With it the Mac asked, in Gate C |
| OpenScreens | The number of pixels to a point can change if the largest size in a request for a virtual screen does | The largest size is always the same |
| OpenScreens | It counts the pixels of all monitors, and asks for the video in four strips if there are many | Farpane asked for one whole picture with 16 million pixels in all, and got it |
| OpenScreens | Its **Remote Display** shows the Mac's own monitor in video, without a virtual screen | Smooth does the same by default, which works on the reference Mac |

# What has been tested

This document is the record of evidence for Farpane: what was tried, on what, with which result, what was not tried, and how to repeat it. Unless a result says otherwise, it belongs to a development build. [SPEC.md](SPEC.md) says what Farpane must do, [ARCHITECTURE.md](ARCHITECTURE.md) how it is built, [BACKLOG.md](BACKLOG.md) what is missing, [BUILDING.md](BUILDING.md) how to build it, and [CONTRIBUTING.md](../CONTRIBUTING.md) how to submit changes.

1. [Automated tests](#1-automated-tests)
2. [The protocol on a real Mac](#2-the-protocol-on-a-real-mac)
3. [Picture, sound and network measurements](#3-picture-sound-and-network-measurements)
4. [Linux](#4-linux)
5. [Packages and updates](#5-packages-and-updates)
6. [Manual checks with a real Mac](#6-manual-checks-with-a-real-mac)
7. [Environments that need others](#7-environments-that-need-others)
8. [Not tested yet](#8-not-tested-yet)

## What counts as evidence

A result says only what was seen, on the setup where it was seen. The setups differ in what they can prove.

| Setup | What it is | What it can show | What it cannot show |
|---|---|---|---|
| Scripted Mac | `fake-mac`, a program in this repository that plays a Mac. It has its own implementation of the sign-in and of the encrypted records | That Farpane does what is expected of it, also when things fail | Where a real Mac behaves differently from what is expected |
| Container | A Linux system without a graphics card, with a display server in it, driven by script | That a package installs, starts and draws on that distribution | Speed, a real desktop, a graphics card |
| Real hardware | A physical Mac, PC, card, screen or network | How the parts behave together | Anything about other models, releases or networks |

The words for a result are used as follows.

- **Passed** and **failed** mean that the check was made and seen.
- **Not tested** means that nobody has done it. It does not mean that it fails.
- **Not measured** means that the behavior may have been seen, but no figure was taken.
- **Scripted Mac only** and **with a stand-in** mean that something took the place of the real thing, so the real case is still open.
- **Ordinary use** means that the maintainer used a build for their own work and reported what they noticed. It is not a check by a list, and it does not count as passed.

### Reference machines

These names are used throughout.

| Name | Machine |
|---|---|
| The reference Mac | A physical Mac with an M4 Pro on macOS 27.3 |
| The reference PC | A Windows 11 PC with an i7-13700K, an RTX 5080 and a UHD 770 |
| The Linux reference PC | A laptop with Fedora 45, Intel UHD graphics (Comet Lake) and an NVIDIA Quadro P620. [Section 4](#4-linux) has the full list of versions |

macOS 15 and macOS 26 were never tried. Intel Macs are not supported.

## 1. Automated tests

### The suites

Run these before a commit. CI runs only on pull requests and by hand.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings -D clippy::undocumented_unsafe_blocks
cargo test --workspace --locked
```

One test, or one file of integration tests:

```sh
cargo test --locked -p farpane-protocol srp::tests::trusted_groups_are_safe_primes
cargo test --locked -p farpane-session --test session
```

| Suite | What it covers | Needs |
|---|---|---|
| Unit tests in each crate | Wire formats, policy, saved files, the app's windows in GPUI's headless tests | Nothing. Some are marked `#[ignore]` |
| `farpane-session`: `session` | Whole sessions against the scripted Mac, also transport behavior | Nothing |
| `farpane-session`: `files` | Files copied between this PC and the scripted Mac | Nothing |
| `farpane-session`: `check` | The connection check against listeners on this computer. It must send nothing | Nothing |
| `farpane-session`: `only_here` | A process of its own that connects to nothing beyond this PC | Nothing |
| `farpane-session`: `video` | Smooth against the scripted Mac | FFmpeg |
| `farpane-session`: `observed` | What a session says it has seen of its video and sound | FFmpeg for most |
| `farpane-probe`: `gates` | The gates of [section 2](#2-the-protocol-on-a-real-mac) against the scripted Mac: the full passes, and every way the Mac can fall short, each of which must end the connection | Nothing |
| `farpane-probe`: `gate_g` | The probe's measurement of early input and pointer shapes, against a scripted Mac that shows its page | FFmpeg for the runs with Smooth |
| `farpane-media`: `recording` | Decoding of recordings from a real Mac | FFmpeg, the recordings and particular graphics cards |

For the window tests of the app, run `cargo test --locked -p farpane` with one filter, such as `home::window_tests`, `running::password_tests`, `desktop::lifecycle` or `desktop::window_tests`.

### Tests that need FFmpeg or hardware

Tests marked `#[ignore]` say what they need. Most need FFmpeg's libraries: those that the installer and the Linux packages carry. `installer/windows/ffmpeg.sh` builds the DLLs in Docker into `target/windows-ffmpeg/ffmpeg`, and `installer/linux/ffmpeg.sh` builds those for Linux. The command is at the top of each script. Name their folder in `FARPANE_FFMPEG`:

```powershell
$env:FARPANE_FFMPEG = "<folder with avcodec-63.dll>"
cargo test --locked -p farpane-media --lib -- --include-ignored
cargo test --locked -p farpane-session --test video -- --include-ignored --test-threads=1
```

The `recording` tests also need recordings, which show someone's screen and are therefore not in the repository. Name their folder in `FARPANE_RECORDINGS`. They compare against particular graphics cards too.

Other ignored tests need one of these: a graphics card (NVIDIA, or Intel or AMD through VA-API), a sound device, a Secret Service, a session bus without one, a notification service on a private bus with someone to answer, Avahi, a network with a name resolver or a route to the public network, a feed file that a build script wrote, a keyboard hook, or a move of the process to another Windows window station.

The [CI workflow](../.github/workflows/ci.yml) builds FFmpeg from the same scripts and runs the media, video and observation tests with the software decoder, because its machines are not known to have a graphics card. It skips the tests that need a graphics card, a sound device or a recording by name, and the list in that file is the one to use. FFmpeg for Linux needs libva 2.21 or newer. On a CI machine with an older one, the workflow builds libva from source for these tests, and if FFmpeg still does not load, the FFmpeg tests do not run on Linux and the job warns. The Linux CI machine has no desktop: it covers the build, lint, policy tests and GPUI's headless window tests. Cross-target lint does not execute Linux tests.

### Recorded runs

The newest recorded runs are of the development builds of 29 to 31 December 2026.

| Run | Result |
|---|---|
| Whole workspace, Windows | 797 passed, 0 failed |
| Whole workspace, Linux | 810 passed, 0 failed |
| CI with the FFmpeg suites | 866 tests passed on Windows and 881 on Linux, 0 failed |
| Whole workspace in CI | Windows: 797 passed, 0 failed, 86 ignored. Linux: 810 passed, 0 failed, 96 ignored |
| FFmpeg suites for Smooth on Windows, at a still earlier build | 38 and 14 passed, 0 failed |

The last run with a breakdown of the optional tests is from 28 December 2026 on Windows. The default workspace suite passed 654 tests with 74 ignored. A local audit of the same days also ran 58 optional FFmpeg cases successfully across the media, observation and video suites. The remaining 16 required real recordings (13), a keyboard hook, a window station change or a subprocess fixture. These counts describe that checkout. Use the table of checks below to judge a change.

### Which checks a change needs

Use two profiles with different settings, such as `try-a` and `try-b`, and separate loopback ports assigned by the scripted Mac. Give each test its own temporary folder. Recreate the object that owns the state from disk with the same memory vault to check restart behavior. Use controlled completions to exercise both orders of two events.

| Change | Smallest useful check | Additional boundary to exercise |
|---|---|---|
| Saved fields | Interleave rename, zoom, position and wheel changes on two profiles. Remove one before a late report. | Inspect the next desktop settings and reload the file from a fresh owner. |
| Shutdown | Release Home before the close verdict. Try confirmed, unconfirmed, timed out and view-only closes. | Two closing Macs, monitor warnings, failed Home and failed dialog, another surviving window and exactly one exit. |
| File and vault | Inject write, replacement, read, keep and delete failures using temporary files and the memory keeper. | Interrupt between operations and reopen with the same keeper. Verify retry without editing, changed identity, late input, partial deletion and protected files. |
| Session switch | Supply time explicitly and check phase plus requested effects. | Script late frames, refusal, rollback, retry exhaustion, leave during a switch and the first frame allowed to take input. |
| Rendering and input | Exercise dirty rectangles, dependent strips and slow consumers. | Sustain pressure until the scripted Mac actually stalls. Verify ordered key releases, mouse buttons, cancellation, close behavior and layer versus tile alignment. |

Before removing a test, identify the behavior that a user would see it protect. If that behavior still matters, demonstrate that the surviving test fails for the same fault. Consolidate shared setup and use table rows for equivalent cases. Keep separate restart, UI and transport checks when each observes a different outcome. Compare exact wording only when the wording is the contract. Do not include credential values in failure output.

### Timing failures

Bound every wait, and report what was pending when it expires. Use a controlled clock for policy and real sockets for transport. Run the default suite and the heavy optional video jobs separately when investigating timing. Preserve full failure reports before rerunning: a filtered summary once hid whether the packet-loss test missed audio, video or another prerequisite.

A queue that has not changed for 50 ms can still drain later. In the scripted peer that never reads, keep sending when the queue empties. That test failed on Windows CI because the pressure could subside. It sustains the load and reports the pending input on a timeout.

Two failures have no confirmed cause:

- The packet-loss test failed once under concurrent media load. It passed five isolated reruns and a standalone workspace run.
- The probe test `gate_b_measures_every_policy_on_a_scrolling_screen` was too slow once on Windows CI. It passed in the next three runs without a change, so it probably depends on how busy the CI machine is.

The scripted Mac also relaxes its check of the receiver report once the client has left, because the client can close before its video thread has sent the first report for a new offer. That cause is not confirmed either. Binding the socket early did not cure it.

### Clipboard rules

These permanent tests hold the rules for what a paste may do while copies are still on their way.

| Test | Where |
|---|---|
| `a_picture_that_is_made_ready_is_written_only_if_it_may_still_come` (no write in five cases without permission, and one write after the window loses the focus) | `crates/farpane/src/desktop/window_tests.rs` |
| `two_early_pastes_each_get_their_own_copy` | `window_tests.rs` |
| `a_copy_that_cannot_go_pastes_nothing_whenever_it_was_read` | `window_tests.rs` |
| `a_new_copy_cancels_only_the_paste_of_the_old_one` (one round with texts, where the older read ends first, and one with pictures, where the newer one does) | `window_tests.rs` |
| `a_copy_that_replaces_a_secret_is_never_pasted_by_the_old_shortcut` (with and without word from Windows) | `window_tests.rs` |
| `early_copies_and_pastes_reach_the_mac_in_their_order`, `an_early_copy_does_not_outlive_what_allowed_it` | `crates/farpane-session/tests/session.rs` |
| `what_was_kept_for_the_mac_waits_for_another_size_too` | `crates/farpane-session/tests/video.rs` |
| Two tests of the queue for early input | `crates/farpane-session/src/session/early.rs` |

The three guards that decide whether a waiting paste is dropped were removed one at a time, and each time at least one test failed. A fourth check, which ignores a read that was overtaken, has no test of its own: all tests pass without it, because the check of the clipboard's number and of the permission before a copy is sent catches the same cases.

The test of Windows' clipboard runs in a window station of its own and passes with both marks that password managers set. A small program in such a window station also showed, on one PC with Windows 11, that a program which hands its copy over only when it is read does not change the clipboard's sequence number at that moment, although [Windows' documentation](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getclipboardsequencenumber) suggests otherwise. It was not tried with Office itself.

The line that says a picture cannot be used fits a window of 700 × 520, on three lines. The line for a secret copy has a few characters more, in the same box.

None of these clipboard tests used a real Mac or the PC's real clipboard.

### The real window against the scripted Mac

On Windows, with a development build:

- In Standard a click and a word made at once after connecting arrived in order. In Smooth the word did. The scripted Mac does not note clicks there.
- With a scripted Mac that sends pointer shapes, the window showed another pointer over each of four places, in Standard and in Smooth.

### Trying the app and its windows

To try the app without a Mac, start the scripted Mac, which prints its address, user and password, and then Farpane with a folder of its own:

```sh
cargo run -p fake-mac -- --rate 30
cargo run -p farpane -- --folder <empty folder>
```

Smooth also needs `--video <HEVC file>` on the scripted Mac, and FFmpeg for Farpane. A debug build takes `FARPANE_FFMPEG`. A release build looks only in the `ffmpeg` folder beside the program.

Scripted starts must follow these rules.

- Give saved Macs in a test IDs that start with `try-`, and connect them to the scripted Mac. Never copy a real `macs.json`: its entries still have the real Mac's address, and without `--folder` they share its saved password.
- A development build ends at once if it is started without `--folder`, or with a folder that the real settings are or were in (`%LOCALAPPDATA%\Farpane` and `%APPDATA%\Farpane`), unless `FARPANE_REAL_SETTINGS=1` is set. Never set that in a script or a test.
- Use `tools/try-window.ps1` to click and type in a window and to take pictures of it. Its `window` step goes on in another window of the same Farpane, and `ended` checks that Farpane ends by itself. It refuses the real folders, IDs without `try-`, and addresses that are not on this PC. It sets `FARPANE_ONLY_HERE=1`, with which Farpane connects to nothing beyond this PC, does not search the network and asks no server beyond this PC for updates.
- End only processes that the script started, by their ID, because the user's own Farpane may be running.

For layout changes, capture the empty stage, New Mac, a saved Mac, settings, connection checks and errors at the default size, at 1080 × 700 and at about 1093 × 614 logical pixels. Record the actual client dimensions and the display scaling beside the requested size. Test visible keyboard focus, Tab in both directions, Escape and focus return. Screenshots establish layout only, so record checks of screen reader, contrast, text scaling and system motion separately. At 125% the harness measured a client of 1080 × 607 for a request of 1093 × 614, and a request of 800 × 520 was held to 1080 × 560.

A handoff records the revision and how to reproduce it, the changed files and who owns them, the commands and their results, and anything unverified with the equipment that it needs. Distinguish skipped, unavailable and failing tests. For documentation changes, check links and claims about the implementation.

## 2. The protocol on a real Mac

The gates were the first tests, made before the app was built. Each one answers whether a part of Apple's Screen Sharing protocol works as needed. The probe, `farpane-probe`, runs Gates A to F against a real Mac. [Run it](#running-the-probe) only on a Mac with no unsaved work, because some gates change displays or restart media.

| Gate | Subject | Result |
|---|---|---|
| A | Verified and encrypted Exact | Passed, 23 December 2026 |
| B | Pushed updates | Passed, 23 December 2026 |
| C | Another user at the Mac | Passed, 23 December 2026 |
| D | Media decoding | Passed, 23 December 2026 |
| E | Loss recovery | Passed, 23 December 2026 |
| F | Windows UDP | Passed, 23 December 2026 |
| G | The Mac's key | Passed on one Mac, 24 December 2026 |

Apple calls Smooth "High Performance" and Exact "Full Quality". The names appear below only where a wire value or an Apple page is meant.

### Gate A: verified and encrypted Exact

**Pass criterion.** In one session: sign in with SRP and check the Mac's proof. Send `SetEncryption` and unwrap the new key with the SRP session key. Receive a correct lossless frame and send protected input. A wrong proof, missing SRP or a missing new key must each end the connection.

**If it fails.** If encryption does not work, do not offer Exact on that macOS release. If SRP fails, stop and investigate compatibility with an authorized test account. If the Mac cannot provide SRP and encryption, mark account sign-in unsupported on that configuration. Never retry with older authentication.

**Result: passed**, 23 December 2026, from Windows 11 to the reference Mac with Remote Management on. Both sign-in type 36 and type 33 kind 2 signed in, started encryption, delivered a 6016 × 3384 lossless frame that matched the screen by eye, and moved the pointer with plain and protected events.

**Still open.** The failure cases ran only against the scripted Mac. macOS 15 and 26 are not tested. The pixels were not compared exactly. The probe knows a second layout of the sign-in fields (`--fields rootshell`), which was not tried on a Mac.

### Gate B: pushed updates

**Pass criterion.** Exact receives pushed changes while scrolling, never stopping for more than 1 s. With decoding made 4 times slower, at least one way of pushing updates shows 95% of pointer moves within 1 s and loses none.

**If it fails.** Request each update instead, if that stays responsive, and record the update rate.

**Result: passed**, 23 December 2026, from the reference PC to the reference Mac with plain Screen Sharing and Remote Management off. The longest pause between pushes was 251 ms. With decoding 4 times slower, every way of pushing showed 95% of moves within 532 ms and lost none. Requesting each update did as well (516 ms). The method that pauses the pushes paused 60 times in about 10 s, roughly once per update, so its rule of 100 ms was too eager.

**Still open.** The rate stayed at 6 updates a second in every phase, so decoding never fell behind for long and the Mac was never held up. A slow network, and a decoder slower than the Mac, are not tested.

### Gate C: another user at the Mac

**Pass criterion.** With another account active, the flag `0x40` in Exact produces the choice, and a refusal is respected.

**If it fails.** Warn before every connection that another person's screen may appear.

**Result: passed**, 23 December 2026, on the reference Mac, signing in as a temporary account without administrator rights while another user was at the console. The Mac named that user and offered to ask them or to log in separately, but not to share without asking. After a refusal it sent nothing for 3 s and took a second request on the same connection. After consent an encrypted 6016 × 3384 frame arrived.

**Still open.** macOS 15 and 26, an administrator signing in, the separate login, and the Mac at its login window or locked.

### Gate D: media decoding

**Pass criterion.** On Windows, decode consented, non-sensitive samples of 4:4:4 HEVC, H.264-only video and AAC-ELD. Try first the audio configuration `F8 E6 50 00`. Record CPU, GPU and decoder for each.

**If it fails.** Disable the failing format. Do not claim sound in Smooth without a decoder that may be distributed.

**Result: passed**, 23 December 2026, from the reference Mac over Wi-Fi to the reference PC on a wired network, on a 3840 × 2160 virtual screen at 60 Hz.

*HEVC.* The Mac sent 57.8 pictures a second at 35.7 Mbit/s and 96% of the page's frames. The video is 8-bit full-range 4:4:4 with Display P3 colors and the sRGB transfer function. Single red and blue pixels kept their full color. FFmpeg 9.1 software, NVIDIA (CUDA), Intel (Quick Sync) and Vulkan decoding gave identical pixels at about 160, 320, 210 and 320 pictures a second (i7-13700K, RTX 5080, UHD 770). Software needed 29.5 s of CPU time for 20 s of video, and hardware under 1.2 s. FFmpeg's D3D11 decoding fell back to software on both cards. Decoding at normal speed kept the video engines about 13% busy on NVIDIA and 29% on Intel.

*Sound.* The sound is AAC-ELD with `F8 E6 50 00`. FFmpeg decoded 21 s without errors, with left and right correct. The sound has no SBR, which FFmpeg's own decoder rejects in low-delay streams.

*H.264.* It arrived as 8-bit full-range 4:2:0 High profile with the same colors, at 44.7 pictures a second and 13.5 Mbit/s, showing 75% of the page's frames. Pictures arrived about 21 ms apart, so the Mac probably cannot encode this size faster. Software and all five hardware paths, D3D11 on both cards included, gave identical pixels at 256 pictures a second or more. Large areas had the right colors, but alternating red and blue pixels all came out red.

*Start of the video.* In the H.264 run no packet was lost: 41 came 1 to 2 ms late, during the first full picture. The probe did not wait for late packets, so it dropped that picture and needed 1.16 s and 3 requests to get another. The HEVC run had 390 missing or late packets at the start, probably for the same reason. A Mac can also close a connection that is made just after a session ends, so wait and try again.

**Still open.** A laptop with integrated graphics, H.264 at smaller sizes, macOS 15 and 26, and which decoder may be distributed.

### Gate E: loss recovery

**Pass criterion.** Drop single packets and bursts. Compare keyframe requests, acknowledged refresh and stand-in pictures. The image recovers without reconnecting.

**If it fails.** Restart media once, then offer Standard.

**Result: passed**, 23 December 2026, on the reference Mac and PC, by throwing away received packets on the PC. The picture always came back without reconnecting.

| Loss | Codec | Frozen with refreshes (up to 27 KB) | Frozen with keyframes (about 1.6 MB) |
|---|---|---|---|
| One lost packet | HEVC | 84 to 154 ms | 106 to 530 ms |
| 100 ms without packets | HEVC | 189 to 278 ms | 197 to 918 ms |
| One lost packet | H.264 | Has keyframes only | 137 to 693 ms |
| 100 ms without packets | H.264 | Has keyframes only | 339 to 1273 ms |

All four decoders gave identical pixels for the whole HEVC recording, and every refresh was made only from pictures that had arrived.

*Steady loss is another matter.* The Mac sends about one repair a second. At 0.1% random loss HEVC showed 18 to 26 pictures a second and H.264 14, with freezes of about a second and up to 6.7 s for keyframes. At 1% both showed under one a second, and apart from one moment the picture came back only when the loss stopped. Refreshes were not tried fairly there, because the probe changed to keyframes after 1.5 s.

*Decoding on without a repair* left FFmpeg silent by default. When forced, the picture was no closer to the original than a frozen one, and had not recovered after 4 s.

*Stand-in pictures* were tried on Gate D's recording, with a throwaway program. A copy of the previous picture, 213 bytes long, took the place of each lost one, and all four decoders accepted it with identical results. Scrolling text kept moving and stayed mostly readable, with smudges and some wrong characters. Measured by PSNR this was only slightly better than a frozen picture, about 17 dB against 16. It does not repair anything, so a refresh is still needed. Refreshes came from pictures up to 59 back, and still listed them, so the two can probably be combined. Farpane does not use stand-in pictures.

*Waiting for late packets* worked: 345 HEVC packets came up to 13.8 ms late, and the first picture was usable within 15 ms of its first packet.

**Still open.** Loss on a real network rather than a simulated one, refreshes at 1% loss, a still screen when the last packet of a change is lost, and stand-in pictures followed by a refresh in one live stream.

### Gate F: Windows UDP

**Pass criterion.** A standard user with the default firewall settings and no added rule receives media after Farpane sends first. Two sessions that use the same local ports stay separate.

**If it fails.** Offer Standard when UDP is blocked. Limit Smooth to one session.

**Result: passed**, 23 December 2026, on Windows 11 with the firewall on and its default settings, without administrator rights. The PC's user is an administrator, but the probe was not elevated.

| Run | Sockets and firewall rules | Pictures a second | Remarks |
|---|---|---|---|
| First | Connected sockets. No rule for the probe at the start. Windows added rules that block incoming TCP and UDP when the probe opened its ports | 56.7 | 5 s of video and sound arrived |
| Second | The unconnected socket that sessions share, with those block rules in place from the start | 56.9 | Nothing lost |
| Third, 24 December | The unconnected socket where Windows had no rule yet | 51.0 | 152 of about 19,450 video packets never arrived, and the picture came back after two more keyframes |

In the third run Windows had counted no packets dropped for a full socket since it started, so the packets were lost earlier on the way, probably on the Mac's Wi-Fi. A user who ignores the firewall question or clicks Cancel can therefore still use Smooth.

*Two sessions on one port*, tried without video on Windows 11. With two sockets sharing a port, each connected to its own sender, all packets went to the first and the second sender's were lost, both on loopback and from two ports on the Mac. One shared socket received all 4,000 packets from the Mac and could tell the senders apart.

**Still open.** A PC whose policy blocks more than the defaults, other firewall products, whether the question can be avoided, and two sessions with two real Macs. Two scripted Macs that name the same ports work.

### Gate G: the Mac's key

**Pass criterion.** The RSA key of sign-in type 33 stays the same across connections, a restart, turning Screen Sharing off and on, and a macOS update. It differs between two Macs. Record whether the Mac shows the key or its fingerprint locally.

**If it fails.** Keep automatic use of one saved password at another address disabled. Sharing credentials across routes also requires proof that is tied to the session (N4 in [SPEC.md](SPEC.md)). Complete this gate and the additional identity checks before credentials are shared across routes.

**Result: passed on one Mac**, 24 December 2026, macOS 27.3. The type 33 key stayed the same across connections and after switching from Remote Management to Screen Sharing. On that day the Mac's stored key files, `privatekey` and `publickey` in `/Library/Application Support/Apple/Screen Sharing/Keys`, were still dated 8 September 2026. After that date the Mac had installed macOS 27.0, 27.0.1, 27.2, 27.2.1 and 27.3 and restarted at least seven times. `sudo shasum -a 256` of `publickey` on the Mac gave the fingerprint that the probe had reported. So the key that the Mac sends is the one in that file, it survived those updates and restarts, and an administrator can check it on the Mac.

**Still open.** Whether two Macs have different keys, macOS 15 and 26, and what makes a Mac replace its key.

### Running the probe

```sh
cargo run -p farpane-probe -- <address> --user <user> --gate <a to g>
```

`farpane-probe --help` says what each gate does to the Mac and what it saves. Gate A saves a screenshot of whatever the Mac shows, and Gates D and E record the Mac's screen. Gates B, D, E and G need one of the pages in `crates/farpane-probe/pages/` open full screen on the Mac. The probe never uses a sign-in weaker than SRP.

The probe's `--gate g` is **not** Gate G of the table above. It measures whether the Mac gets every key and click right after connecting, in each picture mode, and what brings the pointer's shape in Smooth. It is the only one that clicks and types, and only once it has found its page in the Mac's picture, onto that page.

### Other findings on the reference Mac

#### Right after connecting

- **The Mac ignores keys and clicks for about 2 seconds after signing in.** The reference Mac ignored the first 2.07 s after that in Smooth, and 2.19 s in Standard and Exact, measured with the probe on 29 December 2026. The time counts from signing in, not from the first input. Farpane therefore keeps input for 2.5 s after signing in and then sends it in order.
- **With that wait, all input arrived.** On 30 December 2026 all 40 keys and 40 clicks arrived in each of Smooth, Standard and Exact. About half of them had been kept back and went out at once. This was measured with the probe's `--gate g`, over the same sessions as the app, and not in the app's window.
- **Lock when disconnecting works right after connecting.** On 30 December 2026, in the app's window on Windows, eight sessions in a row had the setting on: three in Smooth, and the others in Standard and Exact, without and with the sound. They were left 0.9 to 1.7 seconds after signing in, while the Mac still ignored input. Each time Farpane waited and sent the lock, and the Mac ended the session 2.5 to 2.6 seconds after signing in, with no error. The Mac does not report that it is locked, so that it was locked is what the maintainer saw. The sound has a second connection just after the first. Once the lock went out only 1.4 seconds after that one had signed in, so the Mac does not seem to ignore input for longer then.
- **The Mac shows its screen three times as large in every second connection of the probe.** In the measurement of 29 and 30 December 2026 it showed the screen that large around the pointer in every second connection, and as usual in the others. The probe sends nothing that zooms, and it did not happen while another viewer stayed connected. What causes it is not known. The probe connects again when it sees it.
- **The pointer's shape arrives in Smooth.** The reference Mac sent 6 or 7 of 8 shapes with every way of asking, and the maintainer saw them in the app's window.

#### Ending and switching sessions

- **The Screen Sharing service quits about 0.2 seconds after its last session.** Whoever connects just then is cut off before the sign-in, and for about 8 seconds after that the Mac hangs up on everyone. On 24 December 2026 the reference Mac did this in 2 of 4 changes without a pause, whatever the quality. It never did after half a second or more.
- **A closed session drops what it has not decoded.** Decoding what the Mac had already sent took up to 72 seconds in an unoptimized build.
- **Closing can take a while.** A Mac that is sending a whole picture reads nothing meanwhile. The reference Mac took 0.9 seconds just after a change to Exact.
- **Switching keeps the Mac unlocked.** On 25 December 2026 the reference Mac was locked to begin with, was unlocked through Farpane, and stayed unlocked through changes of quality and screen. It may still lock at the final disconnect.
- **The Mac can name its media ports twice** before it answers an offer. It did so on 25 December 2026.
- **The Mac's file copy service can crash.** Farpane copies at most four files or folders at once in a session. With 143 at once the Mac's own `SSFileCopySender` crashed, which ended the session (macOS 27.3).

#### Screens and monitors

- **Smooth shows the main monitor only.** On 24 December 2026 showing the Mac's own monitor, without a virtual screen, worked in two sessions, at 3840 × 2160 and up to 60 pictures a second without a lost packet, and the monitor kept its resolution. The built-in display was on as well, so the two had 16 million pixels together. Farpane asked for one whole picture, not for four strips, and got it. The Mac then sends its sound and goes on playing it too, while with a virtual screen its own speakers are silent. On 25 December 2026, asked for the second monitor, the Mac sent the main one all the same.
- **A virtual screen can change the real monitors.** On 23 December 2026 the reference Mac, with a closed lid, went from one monitor at 3008 × 1692 to that monitor at 2560 × 1440 plus the built-in display, and the resolution had to be set again by hand. No message is known that sets a real monitor's resolution.
- **A virtual screen that follows the window** was tried on 25 December 2026. The Mac took each new size within 1 to 2 s, skipped sizes that were already outdated and lost no packets.
- **Sizes of virtual screens.** The sizes of Apple's viewer were tried, and odd ones such as 1733 × 977. The Mac creates virtual screens correctly only at 1x or 2x, and never made one of 5120 × 2880 when the request said that it may grow to 3840 × 2160 at most.

#### Sound, clipboard and network

- **Sound in Smooth does not need a virtual screen.** On 26 December 2026, with music on the Mac, its own monitor brought the same 100 units a second at the same level as a virtual screen.
- **Sound beside Standard and Exact.** On 26 December 2026 it was heard with the reference Mac in Standard, in Exact and with the second monitor, about a second after the picture.
- **Noise.** On 24 December 2026 the maintainer heard noise. The Mac's recordings decode cleanly, but playback kept only 60 ms in reserve and cut hard to silence at every gap. Farpane keeps 60 to 240 ms as the network needs, fades around gaps and fills in lost units. Whether that was the noise is not confirmed on the Mac.
- **Listening by ear.** On 30 December 2026 the maintainer listened to the reference Mac and heard nothing wrong. The statistics show 20.5 minutes of sound in Smooth with one short dropout and nothing lost, and 6.6 minutes beside Standard with two dropouts and one lost packet of 39,839. Standard was not played for the full ten minutes, and Exact, which gets its sound the same way, only for seconds.
- **A password copied from KeePass on the Mac did not reach the PC** (30 December 2026). The Mac sent a single kind of data for it, neither text nor the mark `org.nspasteboard.ConcealedType`. So the Mac seems to keep the text back by itself, and Farpane's own check for the mark is proven only with the scripted Mac.
- **The clipboard worked on Windows** with the reference Mac on 30 December 2026, by the maintainer's report. The log does not say what was pasted.
- **AirDrop and AirPlay disturb the Mac's Wi-Fi.** The Mac's Wi-Fi stopped for about 95 ms every 0.52 s, also in a plain file transfer, which matches the interval of Apple's AWDL, the radio link that AirDrop and AirPlay use. With AirDrop and AirPlay Receiver turned off the stops were gone, and the speed rose from 479 to 685 Mbit/s.
- **Call recorders may take a session for a call.** One on the Mac started recording during Gate E.

## 3. Picture, sound and network measurements

The Mac in this section is the reference Mac. The picture was checked at Windows scaling of 100% and 125% only.

### What each mode sends

The Mac's processor worked about equally hard in all three modes, 10 to 13%, at 3840 × 2160 on 26 December 2026.

- **Exact.** With a full-screen scrolling page at 6016 × 3384: about 6 updates a second at 110 Mbit/s, with pointer moves showing after about a third of a second.
- **Motion in Exact.** With a 5120 × 2880 desktop scaled to 3788 × 2131, the picture changed 15 to 30 times a second while scrolling, and at most 18 full screens a second. Decoding took under 15% of the time, so the PC is not the limit.
- **Standard.** On 24 December 2026 its updates were about 18 times smaller than Exact's (5 KB against 90 KB), but animations were no smoother. The PC waited for data about 95% of the time in both modes, so the Mac sets the pace. A full 3840 × 2160 update takes 8 to 35 ms to decode on an i7-13700K, and its refinement 46 to 60 ms.
- **Smooth.** On 24 December 2026 it showed up to 56 pictures a second and lost no packets. With the recording of Gate D replayed over UDP it drew 60. The RTX 5080 takes about 6 ms to decode each picture, and drawing takes 1.3 ms. At 3840 × 2160 it shows nearly 60 pictures a second.
- **Sound beside Standard and Exact.** It comes over a second connection in Smooth, and the Mac sends its video too, which nobody sees. With a video over the whole 6016 × 3384 screen, a limit of 1, 2 or 4 Mbit/s all brought about 10.5 Mbit/s when the sound connection ran alone, and 15 to 35 beside Standard. So the sound can cost 10 to 35 Mbit/s while much of a large screen moves, because the Mac has a least quality, and a lower limit changes nothing (26 December 2026). Whether the Mac would send that video smaller is not tested.

### Bitrate limit and slow networks

Measured on 24 December 2026 on the reference Mac at 3840 × 2160, with Mission Control opening and closing. The bitrate limit in Farpane's media offer is the ceiling of what the Mac sends:

| Limit in the offer | Rate | Pictures a second |
|---|---|---|
| 60 Mbit/s | about 43 Mbit/s | 55 to 58 |
| 30 Mbit/s | about 19 Mbit/s | 55 to 58 |
| 8 Mbit/s | about 7 Mbit/s | 55 to 58, softer while things move, text still readable |

- A new offer on the same ports changes the limit during a session, with a pause of 0.25 to 0.35 seconds.
- By itself the Mac slows down to about 20 Mbit/s and no further. On a link held to 10 Mbit/s the picture froze for seconds at a time. With Farpane making a lower offer when packets queue or get lost, the same link gave about 55 pictures a second after 3 seconds.
- On a link of 30 Mbit/s that drops what it cannot queue, telling the Mac the longest run of lost packets in each report was enough on its own to go from an almost wholly frozen picture to between 20 and 50 pictures a second, and to about 57 together with the lower limit.
- Fewer pictures or pixels are not needed: even 8 Mbit/s carries full movement.

The slow links were emulated in the measuring tool (`crates/farpane-session/examples/smooth.rs` measures without them). No real slow network has been tried.

The Mac's limit for High Performance stands in [Apple's published requirements](https://support.apple.com/en-ie/guide/mac-help/mchl1883115d/27/mac/27): UDP 5900 to 5902, a 75 Mbps network for a single 4K display and a virtual screen of at most 3840 × 2160.

### Decoders

Farpane tries NVIDIA's decoder, Intel's Quick Sync, Windows' own Direct3D 11 decoder and then software.

**Correctness.** Each route was checked pixel for pixel against software decoding once on 300 pictures, and the tests check 80, at 3840 × 2160: NVIDIA (RTX 5080) and Intel (UHD 770) in 4:4:4 and 4:2:0, and Direct3D 11 on both cards in 4:2:0, the only kind it takes. No AMD card has been tried.

**Time per picture.** A picture takes about 5 ms on NVIDIA and 14 ms on Intel in 4:4:4, and 7 ms in software with four threads and far more work for the processor. Software works on four pictures at a time and so holds three back. Several threads on one picture took 24 ms, no better than one, because the Mac's video is not made for that.

**Which one to take.** On 25 December 2026, with a recording of 3840 × 2160 at 60 pictures a second, all three kept up:

| Decoder | Time spent decoding | Farpane's use of one processor core | NVIDIA card |
|---|---|---|---|
| NVIDIA RTX 5080 | 46% | 29% | 14% busy, its decoder 13%, 55 W |
| Intel UHD 770 | 78% | 57% | 11% busy, its decoder 0%, 46 W |
| Software | on four threads of its own | 98% | 9% busy, its decoder 0%, 44 W |

The power is that of the NVIDIA card alone, not of the PC. Intel spares the NVIDIA card a little, at the price of more work for the processor, and has less room for larger screens. The NVIDIA card draws the window either way. Keeping pictures on the card instead of copying them to memory and back would save about 2 ms each, on NVIDIA only. That is not built.

**A small card that falls behind.** Without decoding several waiting pictures at once and converting only the newest, a small NVIDIA card let up to 60 pictures wait at 3840 × 2160, which is a second of delay.

**A decoder that fails.** On 25 December 2026, in sessions with the reference Mac, each decoder in turn was made to report a failure. The picture came back within 0.1 s, or 0.7 s when Intel had to start first. The driver itself never failed, and something on the screen always moved.

**Intel after a pause.** On Windows, if no picture came for about 0.3 seconds or longer, Intel's decoder sometimes takes 200 to 500 ms for the next one, so the picture comes late after a short rest. It was seen on 29 December 2026 in the statistics of a real session in 4:4:4 at 3840 × 2160, and with a small program that only decodes, on the UHD 770 beside the NVIDIA card. NVIDIA takes 7 to 9 ms there. Automatic prefers it, so this meets PCs with Intel alone, or where Intel is chosen. Whether it also happens where Intel's graphics draw the window is not known. Keeping the decoder awake with small work during a pause, which costs power, is not tried.

**Memory of the graphics drivers.** Measured on 26 December 2026 with private memory and handles, over 240 rounds with one kind of video for each decoder, as in a session, and all three at the same time:

| Decoder | Memory growth each time | Handles |
|---|---|---|
| NVIDIA | about 0.03 MB | none left open |
| Direct3D 11 | about 0.1 MB | none left open |
| Intel | about 0.25 MB, and it slowed down | 3 more in all. Its run ended after 139 rounds |

Switching a decoder back and forth between 4:4:4 and 4:2:0 leaves up to 2 handles and about 0.5 MB behind each time, but no session does that. FFmpeg stayed loaded in this run, as it does in a session.

**Intel's library.** A test run ended once in the control library of Intel's driver, which was unloaded while a thread of the driver was still in it, by Windows' error log. A second crash of the video tests left no entry, so its cause is not known. Farpane has kept that library loaded since 25 December 2026. Twelve earlier runs of the video tests under a debugger, without the library kept loaded, did not crash either, so nothing proves that keeping it loaded was enough.

**Overlays.** RivaTuner Statistics Server, which comes with MSI Afterburner, rewrites the start of four DXGI functions in every program that draws. It crashed Farpane on 24 December 2026, when one thread made a swap chain while another was inside RivaTuner's hook. Farpane asks RivaTuner to change nothing, and its overlay does not show in Farpane.

**Variable refresh.** Drawn straight to the screen, NVIDIA's G-Sync took Farpane's picture for a game: on a 240 Hz monitor the refresh jumped between 4 and 24 ms and flickered. Composed by Windows, the monitor stays at 4.2 ms with G-Sync inactive. The cost is probably up to one refresh of extra delay on every display, about 4 ms at 240 Hz and 17 ms at 60 Hz. That is an estimate and has not been measured.

### Large screens and strips

Above 8,912,896 pixels Farpane asks the Mac for four strips. The following was measured on the reference Mac by asking for four at 3840 × 2160, in both kinds of color, for up to 100 seconds at a time.

- The Mac then sends about 100 frames a second, more than with whole pictures (57). NVIDIA's decoder takes four strips at a time to keep up.
- The Mac answers a refresh request with pictures that need ones it never sent, which only a software decoder reports. So Farpane asks for a keyframe, which comes within about 25 ms, even right after another.
- The Mac's sender reports do not help to notice a lost strip. On 25 December 2026, over 30 seconds at 5120 × 2880, they counted the packets of the first strip only, never of the other three.
- Losing the whole last strip looks like a strip that was left out. That did not happen in tests with losses of 0.2% and 0.5% followed by a pause. With each of the 323 last strips of a recording lost in turn, Farpane noticed all but the very last, and every picture that it still decoded was right. If neither a later packet nor a later picture's header gives the loss away, the last strip stays out of date until something changes there.

On 25 December 2026 a virtual screen of 5120 × 2880 pixels at 2560 × 1440 points ran on the reference Mac for ten minutes, with Mission Control opening and closing and 0.2% of the packets dropped. The Mac sent about 25 pictures a second at 19 Mbit/s, and without losses 30 at 39 Mbit/s. At 3840 × 2160 the same movement gave 48. The PC (RTX 5080) never fell behind, so the Mac sets that pace. In ten rounds with 0.5% dropped, a new keyframe after a pause changed nothing in nine. In the tenth it changed 0.02% of the pixels, as also happened without losses when the Mac's own picture changed.

No real monitor above 3840 × 2160 has been tried.

### Layer against image tiles

On Windows, Farpane draws the picture on a layer of its own beneath GPUI's, and falls back to image tiles if the layer cannot be made. `crates/farpane-canvas` compared the two on 24 December 2026, with an RTX 5080 on Windows 11 and a generated scrolling page. At actual size both matched the picture in every pixel outside the bar, at 125% and 100% Windows scaling, panned, after a resize and after moving to another display. The bar stayed on top, and clicks reached the right picture pixel or the bar. Both kept up with 60 pictures a second in a 1600 × 900 window:

| Picture | Layer, share of one core | Image tiles, share of one core | Layer upload | Image tiles, copy and upload |
|---|---|---|---|---|
| 1920 × 1080 | 5% | 44% | 0.4 ms | 1.8 ms |
| 3840 × 2160 | 10% | 62% | 1.6 ms | 6.1 ms |
| 6016 × 3384 | 29% | 131% | 4.0 ms | 17.2 ms |

Times are medians. The rate counts pictures given to Windows, not pictures seen on the screen. The whole test process had 296 to 671 MiB of private memory committed with the layer and 190 to 708 MiB with image tiles. One processor core reported a corrected hardware error minutes before these measurements, so repeat them on a sound PC. Still open: integrated graphics, 150% and 200% scaling, dragging the window's edge, full screen, tearing, and recovery after the graphics driver restarts.

### Checks for a GPUI upgrade

The layer depends on a copy of GPUI's Direct3D renderer in `vendor/gpui_renderer_d3d11`, so these checks are made at every upgrade of GPUI. [ARCHITECTURE.md](ARCHITECTURE.md) has how to make the changes again. Test on Windows, best with two displays of different scaling. Nothing here needs a Mac.

| What | How | Right if | Result |
|---|---|---|---|
| Layers and input | `cargo run --release --locked -p farpane-canvas --example canvas-bench -- --check` | All eight lines say PASS: every pixel matches at actual size, panned, resized and on the other display, the bar stays on top, and clicks reach the right pixel or the bar | Passed on 28 December 2026, at 125% and 100% |
| Image tiles | The same with `--route image`, and Farpane with `--drawing tiles` in a Standard session with the scripted Mac | As above, and the session looks the same as on the layer. Tiles cannot show Smooth, which ends with an offer to use Standard | Passed on 28 December 2026 |
| Speed | The same with `--live --picture 1920x1080 --rate 30 --seconds 30` | The times are near those of [slow drawing](#slow-drawing) | No result is recorded for this row |
| A graphics driver that restarts | A session with the scripted Mac, then Win+Ctrl+Shift+B, which blanks all of the PC's screens for a moment | The picture and the bar come back, and the log says "the layer starts over" | Not tested |

### Mixed frames

In Standard and Exact, Farpane copies only a finished frame into the buffer that is drawn. Against the scripted Mac at 1920 × 1080 and 60 frames a second:

| State of the rules for when a frame is shown | Frames that mixed two frames |
|---|---|
| Without the changes below | 82% |
| With the shorter pauses, and no copy | 42% |
| With the copy | none |

How it is on a real Mac was not measured.

### Slow drawing

`canvas-bench --live` draws a whole session with the scripted Mac as the window does, while the pointer moves and keys are pressed. Measured on 27 December 2026 with a release build on the reference PC (Windows 11, i7-13700K, RTX 5080), in a window of 1600 × 900 pixels. The scripted Mac ran in the same process and changed the whole page 30 times a second, in four updates each time. Smooth decoded a synthetic recording on NVIDIA, which is much smaller than real video. After 10 seconds of warming up, each row has three samples of 30 seconds together, and they agreed. Times are in milliseconds: the median, the 95th and the 99th percentile. **Held** is a wait that was added while the picture is locked, as a slow upload would, and **late** is one after that. Both are artificial and say nothing about the graphics card.

| Picture | Added wait | Drawn a second | Updates a second | Upload | Picture locked | Decoder waits for it | Age when shown | Data waits | Fell behind |
|---|---|---|---|---|---|---|---|---|---|
| Standard, 1920 × 1080, 115 Mbit/s | none | 30.0 | 120.0 | 0.36 / 0.53 / 0.81 | 0.36 / 0.53 / 0.81 | 0 / 0 / 0 | 12.3 / 13.4 / 14.4 | 0 / 0 / 0.3 | never |
| | 20 held | 30.0 | 120.0 | 0.35 / 0.45 / 0.63 | 20.7 / 20.9 / 21.2 | 0 / 2.8 / 16.6 | 32.4 / 33.6 / 34.8 | 0 / 0.2 / 3.2 | never |
| | 20 late | 30.1 | 120.0 | 0.36 / 0.46 / 0.63 | 0.36 / 0.46 / 0.63 | 0 / 0 / 0 | 12.3 / 14.7 / 16.9 | 0 / 0 / 0.3 | never |
| | 50 held | 19.4 | 39.7 | 0.14 / 0.28 / 0.50 | 50.5 / 50.8 / 51.1 | 50.4 / 50.9 / 51.3 | 56 / 102 / 103 | 487 / 908 / 982 | 65 times |
| | 50 late | 19.5 | 120.0 | 0.37 / 0.49 / 0.74 | 0.37 / 0.49 / 0.74 | 0 / 0.4 / 0.7 | 46.2 / 60.6 / 62.5 | 0 / 0.1 / 0.4 | never |
| Standard, 3840 × 2160, 407 Mbit/s | none | 26.7 | 106.4 | 1.57 / 1.73 / 1.92 | 1.57 / 1.73 / 1.92 | 2.9 / 3.7 / 3.9 | 37.7 / 38.6 / 39.0 | 0 / 2.5 / 4.1 | never |
| | 50 held | 18.2 | 37.8 | 0.82 / 1.36 / 1.82 | 51.2 / 51.8 / 52.2 | 50.9 / 51.7 / 52.2 | 61 / 105 / 106 | 461 / 891 / 950 | 61 times |
| Smooth, 5120 × 2880 | none | 60.0 | 60.0 | 2.13 / 2.43 / 3.00 | 2.13 / 2.43 / 3.00 | 0 / 0 / 0.3 | 2.2 / 2.5 / 3.1 | not measured | never |
| | 20 held | 43.7 | 43.7 | 2.41 / 2.95 / 3.24 | 22.8 / 23.3 / 23.6 | 29.3 / 37.2 / 46.8 | 22.9 / 23.5 / 23.8 | not measured | 496 times |
| | 20 late | 43.8 | 60.0 | 2.36 / 3.04 / 3.55 | 2.36 / 3.04 / 3.55 | 0 / 2.0 / 2.3 | 17.8 / 22.8 / 23.2 | not measured | never |

- **Age** begins with the first change since the last drawing, so in Standard it includes the time in which the Mac sends the other updates of the same page. At 3840 × 2160 the scripted Mac reached only 26.7 pages a second.
- **Fell behind** is how often the Mac was asked to stop in Standard, and how often the pictures up to the next keyframe were passed over in Smooth.
- The drawing thread never waited longer than 0.7 ms for the picture. In every run at most 4 inputs waited, and one at the 99th percentile. All 1000 keys were pressed and released on the scripted Mac, in order.
- Drawing that is late costs only pictures. Only an upload that keeps the picture locked for longer than the Mac needs to send the next one holds up the decoder, and then the pauses keep what waits below about 1.1 seconds. A real upload takes 0.4 to 3 ms, so nothing about the buffers was changed.
- Not measured: the app's own window, image tiles, integrated graphics, and how full Smooth's queues are, of which only the overflow is counted.

**Repeating these measurements.** Use the same release build, driver, decoder, rate and resolution for each comparison. Record the rate actually delivered. Separate the time waiting for the screen lock, the time holding it, upload, presentation and the age of the presented frame. Report the median, p95 and p99 with the depth of the input queue. Compare normal drawing with a delay inside the callback and a delay after the lock is released. Repeat at least 20 cycles of connecting and disconnecting and compare settled threads, handles and private memory across batches. Include synthetic Smooth when the codec fixture is available. A new snapshot or buffer must improve measured latency enough to justify the additional copying and memory, while it preserves dependent updates and the order of input.

### Memory, threads and handles on Windows

The process with the scripted Mac in it had 215 MiB in Standard at 1920 × 1080, 400 MiB at 3840 × 2160 and 930 MiB in Smooth at 5120 × 2880. Within a session of up to two minutes that changed by at most 15 MiB, also when drawing was slow. The last 240 MiB of a Smooth session are released a little over three seconds after it is closed. Sessions were opened and closed one after the other, and counted after that:

| Sessions | Threads, first and last | Handles, first and last | Memory, first and last |
|---|---|---|---|
| Standard, 80 of a moment each | 36, 34 | 532, 530 | 166, 128 MiB |
| Smooth on NVIDIA, 80 of a moment each | 40, 36 | 748, 739 | 152, 153 MiB |
| Smooth on NVIDIA, 40 of 8 seconds | 43, 39 | 763, 756 | 153, 153 MiB |
| Smooth on NVIDIA, 4 of a minute, with input | 39, 40 | 747, 746 | 153, 153 MiB |

Unloading FFmpeg after each session and loading it again for the next leaves 18 handles and about 0.25 MB open each time, and 100 Smooth sessions left 1137 handles. Farpane therefore keeps FFmpeg loaded once a session needed it, which costs about 15 MB.

## 4. Linux

Farpane for Linux is one program for Wayland and X11 with GPUI's own two backends. On 28 December 2026 Standard and Exact sessions worked with the scripted Mac on GNOME 51, natively and through XWayland. Linux draws every mode as image tiles made on the processor.

What has been tried of the rest, beside the tables in this section and in [section 5](#5-packages-and-updates):

- Passwords through the Secret Service were tried with GNOME's keyring only.
- Smooth and the Mac's sound work with the scripted Mac when FFmpeg's libraries are in the `ffmpeg` folder beside the program. Both graphics cards of the Linux reference PC were tried in 4:2:0 at 1920 × 1080. No AMD card was tried, and no 4:4:4 decoding on a card. At 3840 × 2160 the figures below say what each decoder reaches.
- The request that the desktop shows no screen saver was tried on KDE Plasma, on Wayland and X11, but not on GNOME. Farpane's notifications were seen on both, and the one with a question on KDE Plasma only.
- The request that a Wayland desktop leaves Super and its shortcuts to the Mac's window was tried on KDE Plasma and not on GNOME.

The measurements in this section were made on 29 December 2026 on one machine, the Linux reference PC, against the scripted Mac on the same machine, with made-up pictures only. These are the limits of that machine, a laptop with 6 cores and a small NVIDIA card. A faster machine will move them.

### What the figures say

Tiles made on the processor are good enough for Standard and Exact as far as they could be tested, and for Smooth where the window shows up to 1920 × 1080. They are not good enough for Smooth where it shows more. A Mac with a larger screen is fine in Smooth if the window shows its picture at half the size or less, such as 3840 × 2160 in a window of 1920 × 1080, because Farpane then converts only a quarter of the points. With VA-API that is better than converting all of them, but still not smooth.

| Smooth, the Mac's screen | Pictures shown a second (of 60) | What limits it | Good enough? |
|---|---|---|---|
| 1920 × 1080 | 59 to 60 | Nothing. The drawing thread uses 54 to 71% of a core | Yes, with slow moments (below) |
| 2560 × 1440 | 42 to 52 | The drawing thread (87 to 90% of a core). With VA-API the decoding thread too (83%) | No |
| 3840 × 2160, shown at half the size or less | 54 to 58. With VA-API 34 | With VA-API, copying the picture back from the card | Nearly. With VA-API no |
| 3840 × 2160, shown larger | 22 to 26 | The drawing thread | No |

In Standard and Exact above 1920 × 1080 the rates were held down by the source and by Farpane's decoding thread, not by drawing. Cutting a whole screen into tiles costs about 1.4 ms at 1920 × 1080, 3 to 4.6 ms at 2560 × 1440 and 8 to 10.5 ms at 3840 × 2160 (the "Cut" column [below](#each-picture-by-itself-without-a-window)), within 16.7 ms. Exact did not reach 57 pictures a second above 1920 × 1080 either (42 and 31): the scripted Mac was at 98 to 99% of a core, and Farpane's decoding thread at 90 and 70%.

An accelerated renderer is worth building if windows that show more than 1920 × 1080 are to be smooth on Linux. At 2560 × 1440 the drawing thread is what is full. Without a window the same machine keeps 59 to 60 pictures a second at this size, so there is little to spare. At 3840 × 2160 one picture takes 30 to 37 ms to copy, convert and cut without a window, and 42 to 49 ms in the app, while a picture may take 16.7 ms. There drawing is not the only limit: with VA-API, getting one picture back into memory takes about 31 ms, while decoding it takes less than 1 ms on that thread. A renderer alone would not be enough: it would have to take the decoded picture on the graphics card. The window's own thread was never the limit (33 to 55% of a core), and neither was the Intel graphics that draws the window (15 to 27% busy).

The criteria were written before the figures were read:

| Criterion | Result |
|---|---|
| At least 57 pictures shown a second | Met by Smooth at 1920 × 1080 and by Exact at 1920 × 1080. Not met by Smooth above that, except 3840 × 2160 in full screen on a 1920 × 1080 screen with NVIDIA (58). Not decidable for Standard, because the scripted Mac sends too little |
| Age of a picture at the next frame, p95 at most 33 ms | Not measured to the frame. The nearest figure is the worst wait of each half second, up to the end of cutting. Its p95 is 17 ms for Smooth at 1920 × 1080 with NVIDIA, but 41 to 55 ms with VA-API and software, although the middle picture waits 7 to 8 ms without a window |
| No thread above 80% of a core | Not met by Smooth above 1920 × 1080, by the software decoder's threads at 3840 × 2160 (up to 92%), or by Exact's decoding thread at 2560 × 1440 (90%) |
| No pause (the decoder falling behind) | Met in every run of the build that halves a large picture, with 4:2:0. Software with 4:4:4 at 3840 × 2160 paused in the build that converts every point, and was not measured again |
| No growth of memory, threads or open files | Threads and open files: met. Memory: not met with the C library's default memory pools, where it grew to 420 to 620 MiB over forty sessions. With two pools, which Farpane sets for itself, it stayed at 130 to 205 MiB (see [memory over forty sessions](#memory-over-forty-sessions)) |
| A key reaches the Mac within 50 ms (p99) | Met in every run, also on two processors |

### Setup

| Item | Version or value |
|---|---|
| Processor and memory | Intel Core i7-10850H (6 cores, 12 threads), 30 GiB |
| Graphics | Intel UHD graphics with intel-media-driver 26.3.5, NVIDIA Quadro P620 with driver 580.196.07 |
| System | Fedora 45, kernel 7.3.10, GNOME Shell 51.2, Mesa 26.3.2 |
| Screen | A private headless GNOME session with one virtual monitor of 1920 × 1080 at 60 Hz. The window was maximized (1920 × 1012 inside), except in the repeated sessions. The statistics panel was open. Sound was off. The Intel graphics drew the window |
| Load | The machine's desktop was in use. The one-minute load average at the start of a run was 1 to 5, and up to 8 at the end of the heaviest runs |
| Build | `cargo build --release --locked -p farpane -p fake-mac`. FFmpeg is the project's own build (`installer/linux/ffmpeg.sh`, libavcodec 63), in `ffmpeg/` beside the program |

Headless means that nothing was scanned out to a real monitor. The figures say nothing about a real monitor's refresh, its delay, tearing, variable refresh, scaling above 100%, or two monitors.

**The pictures.** For Standard and Exact, `fake-mac --rate 60` sent a page of text that scrolls, in four bands. For Smooth, FFmpeg's `testsrc2`, coded with x265 as HEVC, 10 seconds at 60 pictures a second, was played over and over: 4:2:0 for all three decoders, and 4:4:4 for software, because a Mac sends 4:4:4 by default and this machine decodes it in software only. It was 14 to 65 Mbit/s. Real desktops will differ. Standard and Exact were given the setting that asks for every pixel (`fullSize`), so that the whole screen is sent. Without it Farpane asks for no more than the window shows (1798 × 1012 here), and 3840 × 2160 then ran like 1920 × 1080: Exact 60 pictures a second, Standard 44 to 46, both at about 1.4 to 2 ms of drawing each.

Two builds appear in this section.

- The **full-conversion build** converts every point of each picture and copies every decoded picture back from the card. All tables from [In the app](#in-the-app) to the end of the section are from it.
- The **halving build** differs in three ways. Where a picture is shown at half its size or less, each point that is drawn is the mean of 2 × 2 points, so a quarter of them is converted. If pictures wait, a graphics card takes up to three at once, and only the newest is drawn. Only the picture that is drawn is copied back from the card. [A large Mac in a smaller window](#a-large-mac-in-a-smaller-window) compares the two.

### A large Mac in a smaller window

With the reference Mac over Wi-Fi, Standard was quick and Smooth lagged badly in the full-conversion build. In Standard the Mac makes its picture smaller before it sends it. In Smooth it always sends its whole screen, Farpane converted all of it on the processor, and up to 60 pictures waited for the decoder. With the halving build the maintainer used Smooth with the same Mac over Wi-Fi again, on both cards, and saw no lag.

In those sessions with the real Mac (3840 × 2160 in 4:2:0 on a screen of 1920 × 1080), drawing a picture took 38 to 88 ms while things moved in the full-conversion build, and mostly 8 to 16 ms in the halving build. The worst wait to draw fell from about 100 ms to mostly 20 ms or less. With NVIDIA up to 53 pictures a second were drawn, against about 24. These were short sessions of ordinary use, less than a minute in all with the halving build and only 5 seconds of them with VA-API, so they are no measurement of the rates.

The rest of this subsection is measured with the scripted Mac: Smooth 4:2:0, 60 pictures a second, 36 seconds each. "Full" is the full-conversion build with only a new column of the statistics added, and "Halving" is the halving build. Two runs each, in the order full, halving, halving, full. The rows of NVIDIA and software ran before the last of the three changes was in. One more run of each with all three gave 54.9 and 55.3 in the maximized window. The VA-API rows of the halving build have all three changes, and ran later. "Wait to decode" is `decode_wait_ms`, the worst wait of each half second, as median / p95. "Wait to draw" is `draw_wait_ms`, in the same way. The waits and the CPU are those of the first run of each pair. CPU is in percent of one core.

| Mac, window, decoder | Build | Shown/s | Drawing, ms | Wait to decode, ms | Wait to draw, ms | Pauses | Farpane CPU |
|---|---|---|---|---|---|---|---|
| 4K, maximized, NVIDIA | Full | 25.4, 26.3 | 42 | 660 / 998 | 86 / 106 | 9, 8 | 367 |
| | Halving | 54.5, 55.0 | 17 | 18 / 21 | 21 / 39 | 0, 0 | 325 |
| 4K, maximized, VA-API | Full | 22.2, 22.5 | 49 | 750 / 995 | 101 / 116 | 20, 19 | 393 |
| | Halving | 33.7, 33.7 | 16 | 28 / 33 | 18 / 21 | 0, 0 | 230 |
| 4K, maximized, software | Full | 24.2, 24.3 | 45 | 0 / 4 | 90 / 97 | 0, 0 | 581 |
| | Halving | 54.9, 54.4 | 18 | 1 / 11 | 34 / 37 | 0, 0 | 590 |
| 4K, full screen, NVIDIA | Full | 26.2, 26.5 | 41 | 600 / 996 | 84 / 105 | 8, 8 | 365 |
| | Halving | 58.3, 58.3 | 16 | 18 / 20 | 19 / 26 | 0, 0 | 315 |

Where the picture is not made smaller, the rates stayed the same or nearly so:

| Mac, zoom, decoder | Shown/s, full | Halving | Drawing, ms, full | Halving | Wait to decode, ms, full | Halving |
|---|---|---|---|---|---|---|
| 1440p, fit, NVIDIA | 50.6 | 50.0 | 20.5 | 20.8 | 0 / 0 | 0 / 0 |
| 1440p, fit, VA-API | 42.2, 42.1 | 41.8, 42.1 | 24.9 | 25.0 | 20 / 131, 28 / 206 | 13 / 20, 9 / 20 |
| 4K, 100%, NVIDIA | 26.0, 26.5 | 23.1, 25.1 | 41.8, 40.9 | 47.5, 43.3 | 670 / 997, 614 / 999 | 20 / 22, 20 / 22 |

- At 100% zoom, drawing took 5 to 15% longer. This is probably because all the pictures are decoded beside it, 53 Mbit/s of them instead of 40. That was not proven.
- **This machine has slow moments** in which drawing takes twice as long. At 1440p the same full-conversion build showed 26 and then 51 pictures a second. The processor counted no slowing down for heat, and the cause is not known. The rows above leave out the runs in that state, so 1440p with NVIDIA has one run of each build.

**The picture.** At 100% zoom the two builds are equal, pixel for pixel. In full screen, where exactly half is shown, the mean difference is 0.2 of 255, at edges of colors. In the maximized window, where a little less than half is shown, text and thin lines are slightly softer in the halving build, and still readable. No color or place changed.

**Copying back with VA-API** at 3840 × 2160 takes 23 ms a picture. Of that, waiting for the card is 8, the driver's own copy 11, and FFmpeg's copy 4. Sorting its colors takes 7 more. Sending the picture and receiving it takes 0.6.

### In the app

Forty seconds each, after about ten seconds of warm-up. "Shown" counts the commits that changed the window, as the private compositor saw them. It also counts redraws of the statistics panel and other parts of the window (about 2 a second), so it is an upper bound on pictures. "Drawn" is Farpane's own count of pictures cut into tiles. "Drawing" is Farpane's `ms_per_drawing`: copy, conversion and cutting, without GPUI's upload and painting. "Wait" is `draw_wait_ms`, the worst wait in each half second, given as the median / p95 / p99 of those. CPU is in percent of one core.

#### Standard and Exact

| Mode, screen | Shown/s | Drawn/s | Pages sent/s | Wait, ms | Drawing, ms | Farpane CPU | Its decoding thread | Its drawing thread | fake-mac CPU | Memory, MiB |
|---|---|---|---|---|---|---|---|---|---|---|
| Standard 1920 × 1080 | 41 | 39 | 39 | 28 / 30 / 30 | 1.6 | 59 | 27 | 6 | 99 | 237 |
| Standard 2560 × 1440 | 45 | 43 | 21 | 33 / 37 / 38 | 2.3 | 73 | 25 | 14 | 99 | 280 |
| Standard 3840 × 2160 | 39 | 37 | 9 | 10 / 16 / 16 | 3.9 | 77 | 22 | 19 | 99 | 388 |
| Exact 1920 × 1080 | 60 | 60 | 60 | 19 / 24 / 27 | 1.9 | 142 | 79 | 13 | 94 | 235 |
| Exact 2560 × 1440 | 42 | 40 | 40 | 31 / 34 / 39 | 3.5 | 147 | 90 | 14 | 98 | 263 |
| Exact 3840 × 2160 | 31 | 29 | 15 | 45 / 48 / 49 | 6.5 | 141 | 70 | 25 | 99 | 363 |

**The scripted Mac is the limit in most of these rows.** It packs the picture on one thread, which was at 94 to 99% of a core. So these figures are a floor, not Farpane's limit. "Pages sent" is the updates a second divided by four. One page can be drawn in two or more pieces, so more can be shown than are sent. Drawing is cheap here: at most 6.5 ms a picture and a quarter of a core. In Exact above 1920 × 1080, Farpane's own decoding thread is also close to a core (70 to 90%), so a faster source would not give much more there.

#### Smooth

| Screen, decoder | Shown/s | Drawn/s | Wait, ms | Drawing, ms | Pauses | Farpane CPU | Drawing thread | Decoding, busiest thread | Window's thread | fake-mac CPU | Memory, MiB | Intel render / video, % | NVIDIA decoder, %, memory |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1080p NVIDIA | 59.9 | 60.0 | 12 / 17 / 21 | 10.4 | 0 | 226 | 54 | 14 | 37 | 4 | 395 | 23 / 0 | 11, 96 MiB |
| 1080p VA-API | 59.3 | 59.2 | 16 / 55 / 57 | 14.2 | 0 | 307 | 71 | 44 | 45 | 6 | 269 | 20 / 11 | |
| 1080p software | 59.7 | 59.7 | 14 / 44 / 50 | 10.9 | 0 | 274 | 56 | 17 (of 4) | 33 | 4 | 271 | 22 / 0 | |
| 1080p software 4:4:4 | 59.3 | 59.4 | 12 / 41 / 49 | 11.1 | 0 | 319 | 57 | 31 (of 4) | 43 | 7 | 296 | 24 / 0 | |
| 1440p NVIDIA | 52.3 | 50.5 | 40 / 52 / 66 | 19.8 | 0 | 362 | 89 | 35 | 51 | 9 | 450 | 27 / 0 | 19, 118 MiB |
| 1440p VA-API | 42.0 | 40.0 | 55 / 66 / 71 | 25.1 | 0 | 406 | 90 | 83 | 52 | 11 | 326 | 16 / 14 | |
| 1440p software | 52.5 | 50.8 | 42 / 66 / 73 | 19.7 | 0 | 440 | 89 | 33 (of 4) | 48 | 8 | 340 | 27 / 0 | |
| 1440p software 4:4:4 | 47.8 | 46.0 | 42 / 48 / 49 | 21.7 | 0 | 535 | 87 | 62 (of 4) | 55 | 17 | 372 | 26 / 0 | |
| 4K NVIDIA | 26.0 | 24.0 | 84 / 96 / 104 | 41.7 | 9 | 368 | 85 | 60 | 50 | 19 | 580 | 21 / 0 | 32, 190 MiB |
| 4K VA-API | 22.2 | 20.2 | 102 / 118 / 121 | 49.3 | 22 | 391 | 87 | 84 | 53 | 23 | 463 | 15 / 13 | |
| 4K software | 23.7 | 21.7 | 91 / 101 / 106 | 46.1 | 0 | 565 | 91 | 66 (of 4) | 44 | 14 | 499 | 19 / 0 | |
| 4K software 4:4:4 | 23.6 | 21.7 | 83 / 94 / 97 | 44.1 | 14 | 621 | 80 | 92 (of 4) | 54 | 34 | 607 | 20 / 0 | |

Farpane's CPU is that of the whole process, with the threads that live only while one picture is converted. Smooth was run twice, and the rates agreed within 0.6 pictures a second.

### Each picture by itself, without a window

A small program of its own, not part of Farpane, runs a session and does what `cut_tiles` does, with a clock around each step. There is no window, so there is no upload to the graphics card and no painting. It gives what the app does not record: the figures of single pictures, and the queue. Thirty seconds each, after ten. Times are in ms, as median / p95 / p99. "Age" is from the first change in a picture until it is cut. "Held" is the time the screen is locked. The wait for the lock was 0.00 everywhere. "Decoding" is the time in the decoding calls for one drawn picture.

| Mode, screen, decoder | Drawn/s | Age | Held | Convert | Cut | Decoding |
|---|---|---|---|---|---|---|
| Standard 1080p | 40 | 26.3 / 26.7 / 27.7 | 1.5 / 1.7 / 1.8 | | (in held) | 6.3 / 6.6 / 8.2 |
| Standard 1440p | 45 | 20.2 / 22.3 / 23.2 | 2.5 / 3.8 / 4.4 | | (in held) | 7.5 / 9.1 / 9.8 |
| Standard 4K | 40 | 7.0 / 11.7 / 14.7 | 2.8 / 6.2 / 7.0 | | (in held) | 5.1 / 5.3 / 6.3 |
| Exact 1080p | 60 | 13.9 / 15.6 / 25.7 | 1.4 / 1.9 / 2.4 | | (in held) | 7.5 / 11.0 / 19.5 |
| Exact 1440p | 55 | 21.5 / 22.7 / 23.9 | 3.1 / 3.9 / 4.6 | | (in held) | 15.9 / 17.4 / 18.5 |
| Exact 4K | 23 | 44.6 / 46.9 / 48.3 | 6.6 / 8.7 / 9.8 | | (in held) | 39.3 / 43.8 / 45.8 |
| Smooth 1080p NVIDIA | 60 | 7.4 / 8.3 / 8.5 | 0.5 / 0.5 / 0.6 | 5.6 / 6.4 / 6.5 | 1.3 / 1.5 / 1.7 | 4.0 / 4.2 / 4.3 |
| Smooth 1080p VA-API | 60 | 7.5 / 8.4 / 8.7 | 0.4 / 0.5 / 0.6 | 5.6 / 6.5 / 6.7 | 1.4 / 1.6 / 1.9 | 4.6 / 4.8 / 5.4 |
| Smooth 1080p software | 60 | 7.9 / 11.5 / 24.9 | 0.7 / 0.8 / 1.0 | 5.7 / 8.8 / 15.4 | 1.5 / 1.8 / 2.6 | |
| Smooth 1080p software 4:4:4 | 60 | 6.8 / 8.2 / 9.0 | 1.4 / 1.7 / 1.9 | 3.8 / 4.9 / 5.6 | 1.5 / 1.8 / 1.9 | |
| Smooth 1440p NVIDIA | 60 | 12.7 / 16.0 / 18.7 | 0.8 / 0.9 / 1.1 | 9.1 / 10.8 / 11.4 | 2.8 / 4.2 / 4.6 | 7.1 / 8.9 / 16.8 |
| Smooth 1440p VA-API | 60 | 15.8 / 17.7 / 20.8 | 1.0 / 1.0 / 1.3 | 10.3 / 11.7 / 14.0 | 4.6 / 5.0 / 5.4 | 11.1 / 21.5 / 23.3 |
| Smooth 1440p software | 59 | 13.1 / 21.4 / 40.6 | 1.2 / 1.4 / 1.6 | 8.8 / 13.7 / 17.7 | 2.8 / 4.3 / 5.6 | |
| Smooth 1440p software 4:4:4 | 59 | 12.2 / 18.6 / 51.0 | 2.5 / 3.2 / 3.6 | 6.6 / 9.8 / 23.5 | 2.9 / 4.6 / 5.2 | |
| Smooth 4K NVIDIA | 31 | 60.8 / 66.6 / 70.6 | 2.6 / 4.0 / 4.4 | 20.9 / 25.5 / 32.3 | 9.2 / 10.0 / 10.7 | 32.6 / 48.1 / 51.5 |
| Smooth 4K VA-API | 29 | 51.9 / 68.0 / 73.8 | 3.8 / 4.6 / 5.0 | 18.6 / 24.6 / 31.7 | 10.5 / 12.3 / 12.9 | 29.3 / 62.1 / 66.7 |
| Smooth 4K software | 29 | 60.2 / 77.2 / 95.9 | 2.7 / 3.2 / 3.6 | 22.5 / 31.5 / 39.4 | 7.9 / 8.9 / 9.6 | |
| Smooth 4K software 4:4:4 | 29 | 57.4 / 67.3 / 70.2 | 6.3 / 7.9 / 8.6 | 18.3 / 21.5 / 22.9 | 9.7 / 12.7 / 14.1 | |

The decoding time of the software decoder is left out: it works on other threads, so the calls say nothing about it. In Smooth, nothing from the Mac waited in the queue (p99 0 KiB, because the decoder itself holds it back). In Standard and Exact the p99 of the queue was at most 340 KiB and 17 ms, and the most ever was 960 KiB and 42 ms, against a limit of 256 MiB. No packets were lost. Pauses came only with 4K VA-API (12 in 30 s). The times of pictures that were dropped were not measured: Farpane counts pauses, not dropped pictures.

### A slow machine

At 3840 × 2160, with Farpane held to two processors (`taskset -c 0,1`) and the scripted Mac on others, for 60 seconds. A key was pressed or let go eight times a second in the private session (464 events), and the time until the scripted Mac had read it was taken.

| Mode, decoder | Shown/s | Wait, ms | Pauses | Farpane CPU (of 200) | Memory, MiB, start and end | Keys that came, in order | Key to Mac, ms: median / p95 / p99 / most |
|---|---|---|---|---|---|---|---|
| Standard | 42 | 11 / 16 / 20 | 0 | 80 | 304, 304 | all | 1.4 / 6.8 / 11.2 / 14.9 |
| Exact | 34 | 47 / 51 / 52 | 0 | 138 | 278, 278 | all | 1.5 / 11.1 / 14.8 / 17.0 |
| Smooth NVIDIA | 22 | 119 / 132 / 140 | 17 | 183 | 485, 485 | all | 1.4 / 17.2 / 26.2 / 35.0 |
| Smooth VA-API | 19 | 142 / 156 / 186 | 32 | 190 | 366, 366 | all | 1.5 / 28.8 / 38.4 / 45.6 |
| Smooth software | 15 | 221 / 247 / 257 | 20 | 197 | 419, 419 | all | 1.5 / 36.3 / 48.5 / 54.6 |
| Smooth software 4:4:4 | 16 | 175 / 206 / 216 | 34 | 197 | 512, 513 | all | 1.5 / 36.7 / 45.0 / 57.6 |

Input stays quick, and memory did not grow during a run. The queue was not measured here. The picture falls behind by dropping and asking again (pauses), not by piling up.

With all processors, for comparison (40 s, 304 events), the time from key to Mac in ms as median / p95 / p99: Standard 1.4 / 3.7 / 5.5, Smooth VA-API 1080p 1.9 / 8.6 / 12.6, Smooth VA-API 4K 1.6 / 24.9 / 28.2. All keys came, in order.

### Twenty sessions in one Farpane

Farpane stayed open while twenty sessions were connected and disconnected, with the window as it opens. Each was held for about 5 seconds. All sixty connected and closed. Private memory (private clean and dirty pages) five seconds after each disconnect, in MiB, with the default memory pools:

| Sessions | 1 | 2 | 3 | 5 | 10 | 15 | 20 | Threads | Open files |
|---|---|---|---|---|---|---|---|---|---|
| Smooth 1080p, NVIDIA | 181 | 219 | 269 | 324 | 429 | 475 | 518 | 32 throughout | 91 |
| Smooth 1080p, VA-API | 182 | 249 | 249 | 390 | 512 | 530 | 530 | 31 | 80 |
| Standard 1080p | 153 | 210 | 244 | 307 | 419 | 421 | 429 | 31 | 80 |

Memory grew by 280 to 350 MiB over twenty sessions, in steps with level stretches. The next subsection says why.

### Memory over forty sessions

Two memory pools instead of many end the growth, with no loss of rate. The growth is memory that Farpane has freed and that glibc keeps, not a leak that could be seen.

The same binary ran with only the environment variable for the number of pools changed. Forty sessions in one Farpane, Smooth at 1920 × 1080 or Standard. The variable was in the environment when Farpane started. The six runs ran at the same time, each in a private session of its own (load up to 12). "2" marks the runs with two pools. Private memory five seconds after each disconnect, in MiB:

| Run | 1 | 2 | 5 | 10 | 20 | 30 | 40 | Level | After `malloc_trim(0)` |
|---|---|---|---|---|---|---|---|---|---|
| VA-API | 146 | 218 | 305 | 413 | 493 | 545 | 548 | about 548, still creeping | 493 |
| VA-API, 2 | 144 | 153 | 157 | 160 | 123 | 160 | 163 | 120 to 190 | 83 |
| NVIDIA | 149 | 208 | 356 | 465 | 615 | 617 | 623 | about 620, still creeping | 414 |
| NVIDIA, 2 | 132 | 136 | 164 | 163 | 203 | 205 | 205 | 205 | 98 |
| Standard | 124 | 177 | 285 | 381 | 417 | 423 | 465 | 420 to 465 | 424 |
| Standard, 2 | 111 | 118 | 127 | 127 | 131 | 131 | 132 | 131 | 92 |

All 240 sessions connected and closed. Threads and open files stayed the same from the first disconnect to the last (the thread that calls the trim is one of them).

Where the memory is, from `/proc/<pid>/smaps` after the fortieth session, before and after the trim, in MiB:

| Run | Heap | Anonymous mappings of 30 to 70 MiB (glibc's other pools have this shape) | Other anonymous | Program and libraries | Shared with a driver or the compositor |
|---|---|---|---|---|---|
| VA-API | 71, then 19 | 434 in 12, then 431 | 26 | 14 | 3 |
| VA-API, 2 | 79, then 20 | 40 in 1, then 20 | 26 | 14 | 3 |
| NVIDIA | 70, then 19 | 509 in 12, then 351 | 26 | 15 | 3 |
| NVIDIA, 2 | 112, then 21 | 49 in 2, then 35 | 26 | 14 | 3 |
| Standard | 54, then 19 | 329 in 23, then 323 | 26 | 53 | 3 |
| Standard, 2 | 58, then 19 | 31 in 3, then 31 | 26 | 14 | 3 |

- With the default pools, most of the growth is in the anonymous mappings. The heap grew too (27 to 71 MiB with VA-API). With two pools, what growth there is, is in the heap. Driver and compositor mappings stayed at 3 MiB.
- With two pools the memory stops growing, and a trim brings it to 83 to 98 MiB after forty sessions, less than the default has after one. So the sessions do not keep their memory: there is no sign of a leak.
- A trim alone is not the fix. With the default pools it gave back only 41 to 209 MiB. Why the rest stays was not looked into.
- `malloc_trim` was called by a few lines of C preloaded into the process, not by Farpane and not by a debugger. It was in all six runs, and did nothing until the end.

Speed with and without the limit, in the order without, with, with, without, 40 seconds each, one at a time. Each figure is the mean of the two runs.

| Run | Shown/s | Drawn/s | Drawing, ms | p95 of the worst wait in each half second, ms (both runs) | Farpane CPU |
|---|---|---|---|---|---|
| Smooth 1080p NVIDIA | 60.0 | 59.9 | 10.7 | 17, 17 | 233 |
| Smooth 1080p NVIDIA, 2 | 59.8 | 59.9 | 11.1 | 17, 16 | 232 |
| Smooth 1080p VA-API | 59.7 | 59.8 | 12.8 | 23, 42 | 280 |
| Smooth 1080p VA-API, 2 | 59.5 | 59.5 | 13.8 | 39, 49 | 300 |
| Smooth 1440p NVIDIA | 52.4 | 50.7 | 19.8 | 53, 49 | 362 |
| Smooth 1440p NVIDIA, 2 | 52.6 | 50.7 | 19.8 | 51, 50 | 363 |
| Smooth 1440p VA-API | 41.9 | 39.9 | 25.1 | 64, 65 | 406 |
| Smooth 1440p VA-API, 2 | 41.5 | 39.5 | 25.4 | 65, 64 | 405 |
| Standard 1080p | 45.9 | 44.0 | 1.4 | 28, 26 | 61 |
| Standard 1080p, 2 | 45.8 | 43.8 | 1.4 | 27, 26 | 61 |

Rates are the same everywhere. Smooth 1080p with VA-API may cost about 1 ms more drawing with two pools: both runs with the variable were worse than both without (13.6 and 13.9 ms against 12.5 and 13.0, CPU 294 and 306 against 271 and 288, wait 39 and 49 against 23 and 42). Two runs each cannot settle it. The age of single pictures with the variable was not measured. The Standard runs here are without `fullSize`, so their rate is not that of the Standard table above.

Farpane sets this limit itself, in `crates/farpane/src/linux_memory.rs`, before any other thread starts. The figures above are from the variable. A run of the packaged program with its own limit is in [section 5](#gnome-on-a-pc-with-graphics-cards). Not tried with two pools: 3840 × 2160, the software decoder, and sound.

### Not measured on Linux

- Upload to the graphics card and painting, and so the age of a picture at the frame that shows it.
- A real monitor, a real network and a real Mac, except for the short sessions of ordinary use above. Sound.
- Smooth above 1920 × 1080 with 4:4:4 in the halving build.
- Which part of the app's extra time over the program without a window is GPUI's upload, and which is threads and memory getting in each other's way. No profiler was run.
- Standard and Exact with a source fast enough to find Farpane's own limit.
- Intel's share of a second machine, AMD graphics, and X11.

### Repeating the measurements

The scripts are not in the repository. This is what they do.

1. Start a private session bus and a headless GNOME Shell, so that nothing of the real session is used.
2. Make the six films from `testsrc2` with FFmpeg.
3. For each row, start `fake-mac`, and Farpane with a new folder, a Mac with the ID `try-a` and `FARPANE_ONLY_HERE=1`. Sign in by script through the private compositor, and read `/proc` and the graphics cards once a second.
4. For the single pictures, run a small example of `farpane-canvas` that runs a session without a window and does what `cut_tiles` does, with a clock around each step.
5. For the key times, use a changed `fake-mac` that prints when it reads a key.
6. For the memory, connect and disconnect forty times by script and read `/proc/<pid>/smaps`.

## 5. Packages and updates

No package is released. The results below are for development builds, so a new build needs its own run.

### The AppImage

The Linux packages are an AppImage, a .deb and an .rpm with the same program, all built on Debian 13 by `installer/linux/build.sh`, for Debian 13, Ubuntu 26.04 and 26.10, Linux Mint 27, Pop!_OS 26.04 and Fedora 45. Ubuntu 24.04 and older are not supported. Every session in the tables below went to the scripted Mac.

The tables of this subsection are of one AppImage. Later builds got these runs only:

| Later build | What was run | Result |
|---|---|---|
| Adds that copies marked as secret stay on the Mac | Containers, Wayland and X11: start, a second start, Standard and Smooth on Debian 13 and Ubuntu 26.04, and text on the clipboard both ways on KDE Plasma | Passed |
| A later one, with the clipboard's pictures and other additions | KDE Plasma in containers, Wayland and X11 | What a script can judge passed, except two known limits: on X11 KDE decides where a window opens, and a button can stay lit when the pointer leaves the window. Not judged: Alt+F2 on Wayland, which KDE takes for itself. The picture of the dead key was looked at on Wayland only, and those of the settings and the statistics in the light theme |
| The same | Plain Debian 13 and Ubuntu 26.04 in containers | Start, second start, Standard and Smooth passed |
| Later ones, of the clipboard fixes | Plain Debian 13 and Ubuntu 26.04 in containers, Wayland and X11 | Start, second start, Standard and Smooth passed, decoded by the processor |
| The newest one, which the .deb and the .rpm come from | Containers, Wayland and X11: start, a second start, Standard and Smooth on Debian 13 and Ubuntu 26.04 | Passed |

None of the later builds was tried on a real desktop.

The maintainer has used the AppImage of the tables with the reference Mac over Wi-Fi, and everything seemed to work. That was ordinary use.

#### GNOME, on a PC with graphics cards

On the Linux reference PC: Fedora 45, kernel 7.3.10, GNOME Shell 51.2, Mesa 26.3.2, glibc 2.44, libva 2.24.1, Intel UHD graphics with Intel's media driver 26.3.5, NVIDIA Quadro P620 with driver 580.196.07, PipeWire 1.6.12. The windows ran in a GNOME session of their own without a screen, and were clicked and typed in by script. "X11" is the `--x11` option on XWayland, without a window manager, and not a desktop that runs on X11.

| Test | Wayland | X11 | How it was seen |
|---|---|---|---|
| It starts and shows the start window | Passed | Passed | The log's `display:` line and a picture |
| It opens without libfuse2 | Passed | Passed | No `libfuse.so.2` on the system. Opened through `fusermount3` |
| FFmpeg loads from the AppImage | Passed | Passed | The log's `loaded FFmpeg` line |
| Smooth in 4:2:0 at 1920 × 1080, decoded by the Intel card through VA-API | Passed | Passed | The decoder in the log and in every line of the statistics, 60 pictures drawn a second |
| The same, decoded by the NVIDIA card | Passed | Passed | The same |
| The same, with the decoder left to Farpane | Passed | Passed | It chose the NVIDIA card, 60 pictures drawn a second |
| 4:4:4 with VA-API chosen, which this card cannot decode | Passed | Passed | It ends with FFmpeg on the processor, and the statistics panel says "Decoded by the processor" |
| The statistics name the card | Passed | Passed | "NVIDIA Quadro P620" and "Intel UHD Graphics", on one line each |
| A password is saved, used after a restart, and gone with its Mac | Passed | Passed | A Secret Service of the test's own |
| Without a Secret Service the password is typed each time | Passed | Passed | The window says so, and the sign-in works |
| The Mac's sound plays, and stops and returns with the speaker button | Passed | Passed | A PipeWire of the test's own without a sound card, so nobody listened |
| Sound that cannot be decoded leaves the picture | Passed | Passed | "No sound from the Mac" |
| A second start hands over and ends | Passed | Passed | The first went on |
| Text on the clipboard, both ways | Passed | Passed | Made-up text arrived on each side |
| Clipboard "Not shared" sends nothing | Passed | Passed | |
| Typing, and shortcuts with Ctrl | Passed | Passed | They arrived as Command, with the keys let go in order |
| The number pad, with Num Lock on and off | Passed | Passed | Digits, signs and Enter, and with Num Lock off the arrows, Home, End, Page Up, Page Down and Delete. Insert, on the 0, sends nothing, because Farpane does not send that key, and neither does the 5 |
| Letters typed with a dead key | Passed | Passed | é è ê ñ ü arrived, on the keyboard "US, international" |
| The five "Press on the Mac" actions of the toolbar | Passed | Passed | All five arrived |
| Shortcuts with the Super key from the keyboard | Failed in this build | Failed (known limitation) | The desktop takes Super alone and Super+H, and on Wayland Alt+Tab, which was not tried on X11. Super+C and Super+D did arrive as Command. A later build asks a Wayland desktop to leave them: it was tried on KDE Plasma and is not tested on GNOME. On X11 the toolbar is the way |
| A notification of Farpane is shown | Passed | Not tested | GNOME Shell showed "Farpane is already open, but it does not answer" |
| The question about unsaved changes as a notification | Not tested | Not tested | The window showed its own question. Tried on KDE Plasma, below |
| The PC is kept awake during a session | Not tested | Not tested | The session had no `org.freedesktop.ScreenSaver`. With a stand-in for it, Farpane asked on connecting and let go on disconnecting |
| Macs on the network are found through Avahi | Not tested | Not tested | A scripted start may not search the network. The same code's own test found one Mac |
| Memory stays level over forty sessions | Passed | Not tested | Private memory after 1, 10 and 40 sessions in one Farpane: 149, 165 and 165 MiB in Standard, 179, 208 and 207 in Smooth with the NVIDIA card, 180, 210 and 211 through VA-API. All 120 sessions connected and closed. Threads and open files stayed the same |

#### KDE Plasma, in a container without a graphics card

Plasma 6.3.6 on Debian 13, with its own window manager, on Wayland and on X11. Clicked and typed in by script.

| Test | Wayland | X11 |
|---|---|---|
| It starts, and picks the right display | Passed | Passed |
| Sign-in and picture in Standard, Exact and Smooth. In Exact no pixel differs | Passed | Passed |
| The pointer meets the right place at fit, 150% and 75% zoom | Passed | Passed |
| The same three rows with the desktop at 150% | Passed | Passed |
| A Mac of 3840 × 2160 in Smooth, at fit, 100% and fit again: no seams, no shift, right colors, pointer in place | Passed | Passed |
| Typing, dead keys, click and drag, right click, scrolling | Passed | Passed |
| Clipboard both ways, and keys let go when the window loses the focus | Passed | Passed |
| Resize, full screen, disconnect, and the settings after a restart | Passed | Passed |
| The size of the window and full screen come back | Passed | Passed |
| The place of the window comes back | Not tested (Wayland leaves it to the desktop) | Failed (known limitation) |
| Tab, Shift+Tab and Escape | Passed | Passed |
| Notifications, and the question about unsaved changes with both buttons | Passed | Passed |
| The PC is kept awake during a session | Passed | Passed |
| The statistics panel: nothing is cut off | Passed | Passed |
| Alt+F2 reaches the Mac | Not tested (KDE takes it) | Passed |
| A button goes dark when the pointer jumps out of the window | Failed (known limitation) | Failed (known limitation) |

Other results on KDE Plasma: the bar's minimize button, outside full screen, was clicked on Wayland and on X11, and on Windows too. A desktop with a program that holds the clipboard and never answers holds the Mac's window up for 4 s each time the window gets the focus, on Wayland.

#### Other systems, in containers without a graphics card

Weston inside Xvfb, with Vulkan on the processor. The table says which keyboard libraries were used, because Ubuntu's desktop does not bring `libxkbcommon-x11` and `libxcb-xkb`, and the AppImage then uses its own. Every row was tried on Wayland and X11.

| System | glibc | libva | It starts, and takes typing | Keyboard libraries | FFmpeg loads | Standard, and Smooth decoded by FFmpeg | A second start hands over |
|---|---|---|---|---|---|---|---|
| Debian 13 | 2.41 | 2.22 | Passed | The system's | Passed | Passed | Passed |
| Ubuntu 26.04 | 2.43 | 2.23 | Passed | The AppImage's | Passed | Passed | Passed |
| Ubuntu 26.10 | 2.44 | 2.24 | Passed | The AppImage's | Passed | Passed | Passed |
| Linux Mint 27 (the image for building, not a desktop) | 2.43 | 2.23 | Passed | The system's | Passed | Passed | Passed |
| Ubuntu 26.04 without libva | 2.43 | none | Passed | The AppImage's | No, as expected | Standard passed. Smooth is not offered, and the window says why | Passed |
| Pop!_OS 26.04 | | | Not tested | | | | |

Letters beyond ASCII were typed on X11 only, because the tool for Wayland cannot send them. No log of any run had a path in a home folder.

On Ubuntu 24.04 with libva 2.20 an earlier AppImage started and Standard worked, and FFmpeg did not load, because that libva lacks a function it needs. Farpane then has no Smooth and no sound, and says for Smooth: "Smooth needs FFmpeg, which did not load here. Standard works without it."

#### Known limits of the AppImage

- It needs `fusermount3`, which the supported desktops bring. With `--appimage-extract-and-run` it works without it, and then leaves its files in `/tmp`.
- GNOME shows it with a plain icon, because nothing installs its desktop file.
- A build without the address of a feed for updates, as every tested one was, does not look for updates, and **Check for updates** opens the page of releases. That button was not pressed in these runs.

#### Not tested with the AppImage

- A real Mac, item by item
- AMD graphics cards, which take the same VA-API path as Intel
- 4:4:4 decoded by a graphics card
- A login to KDE Plasma or to a desktop on X11, on a real PC
- A GNOME desktop with a screen by this list, a double click on the file, display scaling on GNOME, and several monitors
- Linux Mint 27 and Pop!_OS 26.04 as installed systems
- Input methods, such as those for Chinese and Japanese
- Sound over Bluetooth, a change of the output device, and sleep
- Turning **Remember password** off, as against deleting the Mac

### The .deb and the .rpm

Built from the same source as the newest AppImage in the table of later builds, and tried on 30 December 2026 in containers that had nothing but the bare system, so that a package which asks for too little fails. They were installed by `apt` and `dnf`, used with the scripted Mac without a graphics card, and drew with Vulkan on the processor.

| Test | Debian 13, .deb | Ubuntu 26.04, .deb | Fedora 45, .rpm |
|---|---|---|---|
| It installs with what it needs, and no library is missing | Passed | Passed | Passed |
| Start, and a second start that hands over and ends, on Wayland and X11 | Passed | Passed | Passed |
| Standard and Smooth, on Wayland and X11 | Passed | Passed | Passed |
| FFmpeg comes from the package | Passed | Passed | Passed |
| A newer package goes over it | Passed | Passed | Passed |
| After its removal no file of it is left | Passed | Passed | Passed |

- The release workflow runs a shorter form of this, [installer/linux/try-packages.sh](../installer/linux/try-packages.sh), on a bare Debian 13 and a bare Fedora 45, and the .flatpak on a bare Debian 13. It names the three FFmpeg libraries, looks for missing ones, checks that Farpane loaded its own, waits for the window, lets a second start answer, and opens a session in Standard and one in Smooth with the scripted Mac, on X11. On 30 December 2026 it passed 20 of 21 runs on one PC. In the other, Fedora's server refused a download.
- The same script was tried with five faults on both systems, and failed each time with the right reason: `libavcodec` missing, `libswresample` missing, `libavutil` empty, a library of the system (`libva`) missing, and a window that does not answer.
- It reaches **Connect** with the keyboard, over the buttons between it and **All settings**. A change of these buttons means a change of the script. The step has not run on GitHub's machines yet.
- Both packages ask for the DejaVu fonts, because GPUI does not start on a system that has none of the fonts it knows. That was seen on a bare Fedora. A desktop has such a font anyway.
- On Fedora the package's FFmpeg was also the one used with Fedora's own `libavcodec-free` beside it, which has a file of the same name.
- The packages only recommend a Vulkan driver, because a graphics card's maker may bring another one. `apt` and `dnf` install what is recommended unless they are told not to. Without any driver the window does not open, as seen on Fedora, and only the log says why.
- Not tested: what an installed package shows when there is an update, an installed desktop with its menu and its software center, a graphics card, and Ubuntu 26.10, Mint 27 and Pop!_OS 26.04. The program is the one of the AppImage.

### The package for the Microsoft Store

Tried on 30 December 2026 on the reference PC, as "Farpane Try": a development build that Windows ran from its folder in Developer Mode, with the scripted Mac.

| Test | Result |
|---|---|
| It keeps everything in the folder of its package, and the usual folder is not touched | Passed |
| Started by the path of its own file, it is outside the package. The development build ends then | As expected |
| A second start hands over to the first | Passed |
| A `farpane://` link that Windows opens reaches the open Farpane | Passed. The preview had its address and its quality |
| The taskbar's list has the Mac, and its command connects through the open Farpane | Passed. Nobody clicked on the list itself |
| FFmpeg loads out of the package, and both graphics cards are offered | Passed |
| Smooth on the NVIDIA card, 2560 × 1440 | Passed |
| The settings say that the Store updates it | Passed |
| A saved password has the name for the copy from the Store in Credential Manager | Passed |
| Removing it removes its folder, and leaves that password | Passed |

Not tried: a release build in the package, a copy from the Store and its update, a real Mac, a link while Farpane is closed or while another Farpane has the links too, the tile in the Start menu, the look of the icon in the taskbar, and Microsoft's own check of packages.

### The Flatpak

Made from the .deb by `installer/linux/flatpak.sh`, which `build.sh` starts, and tried on 30 December 2026 with Flatpak 1.16 in a Debian 13 container without a graphics card, and with Flatpak 1.18 on the Linux reference PC, in a private session without a screen. Every session went to the scripted Mac. The tests of this repository ran inside the sandbox, with its permissions.

| Test | Where | Result |
|---|---|---|
| It installs on a bare system and fetches its runtime by itself | Container | Passed |
| Start, a second start that hands over, Standard and Smooth, with its own FFmpeg | Container, X11 | Passed |
| Start on Wayland, drawn by the Intel card, with the window's name that of the desktop file | Linux reference PC | Passed |
| HEVC in 4:2:0 on the NVIDIA card and through VA-API on the Intel card, each picture the same as in software | Linux reference PC | Passed |
| Passwords are kept, replaced and deleted in GNOME's keyring | Container, a keyring of the test's own | Passed |
| Avahi finds a Mac that is announced | Container | Passed |
| Sound plays at its pace, with PipeWire | Container, without a sound card | Passed |
| The same with PulseAudio's null output | Container | Failed, and in the same way without Flatpak |
| The folder for downloads is found where the user moved it, and is written to. The rest of the home folder is only read | Container | Passed |
| The folder for downloads opens in the file manager | Linux reference PC | Passed |
| A `farpane://` link reaches the Farpane that is open. What its window then shows was not looked at | Linux reference PC | Passed |

Not tested: a real Mac, a desktop with a screen, Smooth on a graphics card in the app itself, files that are dragged, the clipboard, keeping the PC awake, notifications, what a software center shows, and KDE Plasma.

[installer/linux/try-packages.sh](../installer/linux/try-packages.sh) does the first two rows. It passed again with the build that has the name `dev.wapenshaw.farpane` and a description for software centers. The other rows are of a build before that, with the name `dev.wapenshaw.Farpane`. Neither the build nor the test has run on GitHub's machines, where the test needs a container with `--privileged`.

### Updates

The feed was served over HTTPS on the same machine. There is no public feed, so nothing was tried with one.

| Test | Result |
|---|---|
| AppImage: a good feed, the update is downloaded, checked, put in place and started | Passed |
| AppImage: a download with a wrong SHA-256, or a symbolic link in the way, is refused | Passed |
| AppImage: a file of the user with the name of the download, which others may read, is left alone | Passed |
| AppImage: what a killed Farpane left behind is cleared at the next start | Passed |
| AppImage: a change that is not saved keeps Farpane open | Passed |
| AppImage, later build: installed and started again with its settings kept. `.Farpane-update` was there with mode 0700 only meanwhile. One that was open to others, or a link, stayed as it was and nothing was installed. Files of the user with the old names stayed | Passed |
| A public feed | Not tested |

If Farpane is killed after a download is ready, `.Farpane-update` stays with the file in it, and the next start removes both. The tests `what_comes_up_while_the_file_is_checked_stops_the_installation` and `what_comes_up_while_setup_starts_keeps_farpane` in `crates/farpane/src/running/update_tests.rs` hold the rule that an update never ends Farpane while anything would be lost, and `crates/farpane/src/update/linux.rs` has the tests that only the checked file is installed. One limit comes from reading the code and was not run: someone who may rename what is beside the AppImage could exchange the folder as a whole between the last check and the rename, and the same person can replace the AppImage itself.

### The website

All of it on 31 December 2026 with Chrome 159 without a window, on Windows 11 with an RTX 5080.

| Test | Result |
|---|---|
| The start page with its 3D scene at 360 to 2560 pixels wide, upright and wide, down to 390 pixels high | Nothing is wider than the page, and the text can be read at each step |
| Opening `/#download` before the scene is there | The downloads stay in view |
| The links over the scene, and the cue to scroll through all steps | Worked |
| Reduced motion, and a browser that cannot create the scene | The plain page stays |
| Chrome's software renderer at 1920 × 1080 | The scene stops by itself, and still follows the scrolling |
| Links between the pages | None is broken |
| Phones, Safari, Firefox and other graphics cards | Not tested |

### Windows packages

| Test | Result |
|---|---|
| Test edition of the installer (29 December 2026): installed, upgraded and uninstalled, and played Smooth with sound from the scripted Mac out of its own `ffmpeg` folder, decoded by NVIDIA, Intel and FFmpeg itself | Passed |
| The Windows installer, with a feed over HTTPS on the same machine | Passed. The record does not say whether an update from inside the app was run |
| Installer of a development build of 30 December 2026, installed over an older one and used with the reference Mac | The lock and the clipboard worked (ordinary use) |
| Portable zip with the scripted Mac: its files stayed in its folder, and the password was found after the folder was moved | Passed |
| Portable zip: the saved Macs outlived unpacking the zip over it, and Smooth played with its own FFmpeg, decoded by NVIDIA | Passed |
| Portable zip: a typed word arrived whole in Smooth | Passed |
| Portable zip on a folder that could not be written to | Tried once |
| Portable zip on a memory stick, and on another PC | Not tested |
| Signing the Windows files with the certificate, in a run of the workflow without a tag (31 December 2026) | Passed. Windows 11 says that the signatures of the installer and of `farpane.exe` in the portable zip are valid, and both have a time stamp. The DLLs of FFmpeg are not signed |
| release-please's settings, on a copy of `Cargo.toml` and `Cargo.lock` | Tried |
| Putting a release together and checking it, with `installer/release-test.ps1` (31 December 2026, on Windows and in a Linux container). It runs the real `release.ps1` and `check-release.ps1` with small files and a stand-in for GitHub | Passed. A complete release was accepted, and all 36 damaged or wrongly signed ones and one that was already published were refused |
| A feed that `release.ps1` signed, read by Farpane's own check (31 December 2026, on Windows) | Accepted with the right key and refused with another one, with a key of the test and with the real one |
| The release of 1.0.0 from its beginning to its end (1 January 2027), downloaded without an account | Passed. All 7 sums were right, Windows 11 says that the signatures of the installer and of `farpane.exe` in the portable zip are valid, and Farpane's own check accepted the feed and the installer with the key that is built in. The six downloads on the website answered. The downloaded files were not installed |
| An update from one public release to the next | Not tested, as there is only one |
| The installer with its license files on a clean Windows | Not tested |
| A test build on GitHub (31 December 2026), as a pre-release with the files for Windows and Linux | Passed. The checksums were right, and the portable zip started on Windows 11 as `1.0.0+test.27`. The other files were not installed |
| Windows' own checks of the downloaded installer | Not tested |

What the linker takes from the runtimes of GCC and MinGW-w64 into the FFmpeg DLLs was checked file by file. It asks for notices only, not for source or object files.

## 6. Manual checks with a real Mac

Most of Farpane was tried with the scripted Mac. It does what is expected of a Mac, so it cannot show where a real one differs. These checks are for a person at a PC with a real Mac. No row of this list has a recorded result with a real Mac from Linux, although the maintainer used it with a real Mac over Wi-Fi, on Wayland and X11, in ordinary use. For Windows, the results that exist are listed [after the list](#what-already-has-a-result-on-windows).

### Before you start

- Use a dedicated test Mac where possible, and a login that may be locked or changed. Use Macs, accounts and networks that you are allowed to use. Never try passwords in a loop, because that can lock an account.
- On the Mac, turn on Screen Sharing and have a user and a password that may use it. Be able to reach the Mac by hand, because some checks lock it.
- Nobody uses the mouse or keyboard at the Mac meanwhile. That ends the session, which is meant to happen.
- Start Farpane with a settings folder of its own, so that its settings and passwords stay apart: `farpane --folder <empty folder>`, or `./Farpane-*.AppImage --folder <empty folder>` after `chmod +x`.
- In the Mac's settings in Farpane, turn on **Statistics**. It shows the pictures a second, the delay and the decoder over the picture.
- Write down the version of Farpane and of macOS, the version of Windows or Linux and its desktop, the graphics card, the display scaling, whether the Mac uses Screen Sharing or Remote Management, the decoder, the result and how long you watched.

Mark each line **passed**, **failed** or **not tested**, and for a failure write what you did and what you saw. The "On" column says where a check applies.

### Connecting

| Check | Right if | On |
|---|---|---|
| Open **Find Macs** | The Mac is listed within 5 seconds, and choosing it only fills in its name | Both |
| Run **Check connection** on it, then **Sign in to find screens** | The check reports the stages that it saw, without sending a password or saving a new Mac. The screen lookup says that it signs in. A refusal does not start a second sign-in by itself | Both |
| Sign in with a wrong password, once | It is refused and says so. Do not repeat it | Both |
| Sign in with the right password in **Standard** | The Mac's screen appears | Both |
| Turn on **Remember password**, close Farpane, open it, connect | It asks for nothing | Both |
| Disconnect and connect again, five times | It works each time | Both |
| Change the address or the account while a request is pending | The late answer leaves the new input as it is, and no saved password is offered for a login that does not match | Both |
| Add the Mac by its `.local` name and connect | It connects without a long wait | Windows |

### Picture and switching

| Check | Right if | On |
|---|---|---|
| **Standard**: read small text, move a window, scroll a long page | Sharp once still, with no torn or old pieces left behind, and no mixed frames while scrolling | Both |
| **Exact**: the same | The colors and the text are as on the Mac | Both |
| **Smooth**: play a video in full screen for five minutes | Smooth, no freezing, no wrong colors. Note the pictures a second and the decoder | Both |
| Run the same for ten minutes on a virtual screen of 5120 × 2880, or on a real 5K or 6K monitor | No wrong areas | Both |
| In each of the three modes, click into a text field as soon as the picture is there and type a word at once | All of it arrives, after 2 seconds at most | Both |
| Change between the three modes while connected | The picture comes back within a few seconds, the Mac does not lock, and input waits for the new picture | Both |
| Switch from Smooth to Smooth, and back from a virtual screen | The Mac stays attended during the change. A change that fails goes back to the last session where one is kept. After closing, compare the real monitors with their arrangement before | Both |
| Change the decoder, then connect again | The running connection goes on. The next one uses the choice or records a supported reason for another. Inspect the diagnostics for FFmpeg versions, the actual format, the display size and the drawing path | Both |
| Zoom, resize the window, full screen and back (Ctrl+Alt+Enter) | The pointer hits what it points at, also in the corners | Both |
| In each of the three modes, move over text, a link and the edge of a window | The pointer takes the Mac's shapes | Windows |
| Choose each monitor of the Mac in turn | The right one is shown, and a change of screen slides in | Both |
| Connect with a virtual screen, then disconnect | The Mac's own monitors are as they were before | Both |
| Let the Mac's display sleep | The card for a sleeping display shows, and the session does not count as lost | Both |
| Touchpad pinch over the picture | The Mac zooms | Both |
| In a session, restart the graphics driver (Win+Ctrl+Shift+B), also with a still screen on the Mac | The picture comes back | Windows |

### Keyboard, mouse and window

| Check | Right if | On |
|---|---|---|
| Type a paragraph with capitals, numbers and signs such as `@ # € / \ ~` | Each arrives once and is the right one | Both |
| Type accented letters with your own keyboard layout, such as é, ü and ñ | They arrive | Both |
| Ctrl+C, Ctrl+V, Ctrl+Z and Ctrl+A in TextEdit | They act as Command on the Mac | Both |
| The same with **Mac-like keys** on | Ctrl is Control, and the Windows or Super key is Command | Both |
| Toolbar, **Press on the Mac**: Command+Tab, Command+Space, Mission Control, Force Quit | Each does that on the Mac | Both |
| Hold Shift, click into another window of the PC, come back | Shift is not stuck on the Mac | Both |
| Left, right and double click, drag a window, select text | As at the Mac | Both |
| Scroll with a wheel and with two fingers on a touchpad | In the right direction, at a usable speed | Both |
| On Wayland in full screen: Super+H, Super+Space, Alt+Tab. GNOME may ask first whether Farpane may have the shortcuts | They act on the Mac as Command+H, Command+Space and Command+Tab | Linux |
| The same after Ctrl+Alt+Home, after leaving full screen with Ctrl+Alt+Enter, and with Super+Escape on GNOME | The Linux desktop has the shortcuts again | Linux |
| Turn **Always on top** on, then open a dialog for a file, a message box and the start window | The Mac's window stays above other programs, also after full screen and minimizing, and steps down for a window of Farpane | Windows |

On X11, Super alone, Super+H and Alt+Tab stay with the Linux desktop. That is known.

### Clipboard and files

| Check | Right if | On |
|---|---|---|
| **Clipboard** on **Both ways**: copy text on the PC and paste it on the Mac, and the other way | The text arrives, also with accents and several lines | Both |
| **Not shared** | Nothing arrives on either side | Both |
| **Both ways**: copy a made-up password in a password manager on the Mac | It does not arrive on the PC. Where the Mac sends the mark for secret copies, the panel says that the copy was left out | Both |
| Copy text on the PC and press Ctrl+V in the Mac's window at once, ten times with a new text each | The new text is pasted each time, never the one before | Both |
| Connect, and within two seconds copy and paste one text and then another | Each paste has its own text, a moment later | Both |
| Do the same with a program that is slow to hand out its text | The new text is pasted, or nothing and Farpane says why | Both |
| Copy a text of more than 1 MB on the PC and press Ctrl+V on the Mac, twice | The first press pastes nothing, and Farpane says why and what a second press does. The second pastes what the Mac had before, and the line goes | Both |
| Turn on **Share pictures**, copy a screenshot on each side and paste it on the other, into Preview or Notes on the Mac | The picture arrives. On Linux only the way to the Mac | Both |
| Toolbar, **Type on the Mac**: the clipboard, into a text field | It asks first, then types the text | Both |
| Copy between two open windows of two Macs, or of one Mac | Record what arrives where, with each direction setting | Both |
| Drag a file and a folder from the PC onto the Mac's picture | They land in the folder that you dropped them on, and open. A sign shows over the picture while they are dragged | Both |
| Drag a file on the Mac out of the window | It lands in Downloads on the PC, and opens | Both |
| Drag a file of some GB onto the Mac's picture, and close the window meanwhile | It asks first, and **Keep copying** goes on | Both |

Passwords that you copy on a Linux PC go to the Mac too while text is shared to it. That is known, and the menu says so.

### Sound

| Check | Right if | On |
|---|---|---|
| Turn on **Sound** and play music on the Mac for ten minutes, in Smooth, Standard and Exact | No clicks or gaps, and it does not drift away from the picture | Both |
| The speaker button in the toolbar | Sound stops and comes back | Both |
| Change the output of the PC while it plays, such as to a headset | It goes on there, or says why not | Both |
| With a Mac that was locked when Farpane connected, mute the sound of a Standard session | The second connection closes while the session goes on, and the Mac does not lock | Both |

### Staying connected and ending

| Check | Right if | On |
|---|---|---|
| Watch without touching anything for longer than the PC takes to blank its screen, and longer than its sleep time | The screen stays on and the PC stays awake | Both |
| Leave a session open for an hour, then use it | It still works | Both |
| Turn the PC's network off for ten seconds, or pull the cable | It says so and connects again by itself | Both |
| Send the PC to sleep and wake it | The same | Both |
| Lose the network in Smooth, so that the Mac may still count the old connection | It connects again. Record whether the Mac still counts the lost connection, so that Auto comes back in Standard | Both |
| **View only** on: click and type | Nothing happens on the Mac | Both |
| **Lock when disconnecting** on, then disconnect | The Mac is locked | Both |
| The same, disconnecting as soon as the picture is there, in **Standard**, **Exact** and **Smooth**, without and with sound | The Mac is locked each time | Both |
| Close the start window, then end a session with **Lock when disconnecting**, once as usual and once with the cable pulled | Only the second one warns that the Mac may not be locked, and only once | Both |
| The same with a second Mac's window open, and with a view-only Mac | Each window has its own outcome | Both |
| Close the start window, change zoom and position in the Mac's window, then disconnect and reopen | Both changes are back | Both |
| Two Macs at once, if there are two, both in Smooth | Each window controls its own Mac | Both |

### The program itself

| Check | Right if | On |
|---|---|---|
| Open the AppImage with a double click | It starts | Linux |
| Install the .deb or the .rpm with a double click | Farpane is in the menu with its icon, starts from there, and opens `farpane://` links | Linux |
| Remove the package and install it again | It is gone from the menu after the removal, and the saved Macs are there after installing again | Linux |
| Start Farpane a second time | The first one is used, and no second one stays | Both |
| Close and open it | The window's size and all settings are as before | Both |
| Delete the Mac in Farpane | It is gone, and so is its password | Both |
| Right-click Farpane's icon in the taskbar, connect from the list, and remove a Mac from it | It connects, and the Mac leaves the list until it is connected again | Windows |

### If something fails

Save **Diagnostics** from Farpane's own settings. It leaves out names, addresses and passwords, so attach it rather than the log. Note the versions of the system, the desktop and macOS, and the graphics card. Leave names of people, computers, domains and addresses out of anything that you share. On a desktop that runs on Wayland, the parts from connecting to clipboard are worth a second run with `--x11`, which tries the other way to draw windows.

### What already has a result on Windows

These have real-Mac evidence on Windows. All of them are described in [section 2](#other-findings-on-the-reference-mac) or [section 3](#3-picture-sound-and-network-measurements).

| Item | Evidence |
|---|---|
| Lock when disconnecting, right after connecting | Passed in the app's window: eight sessions, left 0.9 to 1.7 s after signing in |
| Input right after connecting | All 40 keys and 40 clicks in each mode, measured with the probe and not in the app's window |
| Sound | 20.5 minutes in Smooth and 6.6 minutes beside Standard, by ear and statistics |
| A secret copy from a password manager on the Mac | Did not reach the PC |
| Clipboard | Worked, by the maintainer's report |
| Pointer shapes in Smooth | Seen in the app's window |
| Switching quality and screen without locking the Mac | Confirmed on 25 December 2026 |

The maintainer's ordinary use of a Windows build, where Intel decoded nearly all of it, found no lag in Smooth.

## 7. Environments that need others

These need Macs, accounts, networks or people that were not available. Do not take a simulated answer as proof of a real environment. Record the client build, the macOS version, Screen Sharing or Remote Management, and the result. Keep names of people, computers, domains and raw captures out of the repository. N1 to N9 are the rules for finding and reaching a Mac in [SPEC.md](SPEC.md).

### Nearby Macs through Bonjour (N2)

| Case | Right if | Result |
|---|---|---|
| A Mac on the same network, with Screen Sharing on | Listed within 5 seconds. Choosing it only fills in its name | Passed for the listing, on one network, 27 December 2026. No sign-in was made |
| The Mac gets another IP address | The saved name still finds it | Not tested |
| Screen Sharing is turned off, or the Mac is unplugged | It leaves the list. After an unplugged cable that can take up to 75 minutes, or a Refresh | Not tested |
| Two Macs with the same name on one network | macOS gives one of them another name, and both are listed | Not tested |
| Two Macs with the same name on two networks of this PC | Only one is listed, which is a known limit. The other can be typed by its IP address | Not tested |
| A Mac changes its port or name while the list is open | The row follows after about 30 seconds | Not tested |
| Another subnet, a guest network, or multicast blocked | Nothing is found after 5 seconds, and typing the address works | Not tested |

The tests have equal names on two interfaces only in the model that sorts the answers, not in the part that asks Windows.

**The lookup of a `.local` name on Windows.** Farpane asks the local network itself first. On one PC with the virtual network adapters of Hyper-V and WSL, Windows' own lookup took 15 seconds for each lookup, measured on 29 December 2026. A test program found a `.local` name in 0.03 to 0.29 seconds, 15 times out of 15. Not tested: a session with a real Mac, a VPN, a firewall that keeps the answers out, and a Mac that has only an IPv6 address there. If nobody answers, Windows is asked one second later. If a found address does not answer, Windows is asked too, which is tested with made-up lookups and not on two real networks.

### Tailscale's device list (N6)

Tailscale was not installed where this was built. Its answers were written by hand after the published source of version 1.106.7.

| Case | Right if | Result |
|---|---|---|
| Installed, connected, with a Mac in the tailnet | The Mac is listed with its MagicDNS name, and **Use IP** offers its private address | Not tested |
| Signed out, stopped, or used by another user of the PC | The list says which it is. On a Windows in another language than English it may say that the answer could not be read | Not tested |
| Offline Mac | Listed last, with **Offline** | Not tested |
| MagicDNS turned off | The IP address is used | Not tested |
| Not installed | It says so, and everything else works | Passed, 27 December 2026 |

### Links and files (N7)

| Case | Right if | Result |
|---|---|---|
| `farpane://` link, with Farpane closed and open | A preview, and nothing is contacted before the user goes on | Passed, by command line |
| Save a Mac as a file and open it again | A new Mac without user or password | Passed |
| The installer's box for `farpane://` links: install, click a link in a browser, install again without it, uninstall | It opens Farpane, and the entry goes with the box or the program | Not tested. Inno Setup was not installed where this was built |

### Directory accounts (N8)

Farpane has no sign-in of its own for a directory. The Mac checks the account, and Farpane requires SRP and encryption as for any other. No directory was available.

| Case | Right if or expected | Result |
|---|---|---|
| Local standard account | Signs in. This is the baseline: sign-in, proof, encryption, screen access | Passed on the reference Mac, with an account of that Mac |
| Directory account that may share the screen | Unknown. Try the short name first, then the form that the administrator gives you. Record the SRP availability and the actual access and control rights | Not tested |
| Access through an authorized group of the directory | Unknown. Record the sharing mode, the group permission and whether the connection succeeds | Not tested |
| Account that may not share the screen | One refusal: "The Mac refused the sign-in". A saved password stays as it is, and nothing retries | Not tested with a directory |
| Directory out of reach | A refusal, or no protected sign-in on offer. A local account still works | Not tested |
| The Mac offers no SRP | "This Mac does not offer the protected sign-in that Farpane needs". No password is used, and there is no weaker way in | Passed with the scripted Mac, in `a_mac_without_the_protected_sign_in_is_explained` |

For the administrator:

1. Try a local account of the Mac. If that is refused too, the directory is not the reason.
2. Under System Settings, General, Sharing, check whether the account or its group is on the list.
3. If Farpane says that the protected sign-in is not offered, the Mac decides that before any account is named. Some Macs that are bound to a directory are reported not to offer it, depending on a setting. Nobody has confirmed this with Farpane.

Use a test account that the administrator approved, permitted test windows and the lockout policy. Do not generate variants of user names or try passwords in a loop. Preserve the identity that the user typed, and record the directory type and the account type that the administrator confirmed.

### VPNs and Tailscale as a network (N9)

Farpane does nothing special for a VPN, and no VPN was available. For each network, connect in Standard and Exact without sound, then with sound, and in Smooth with sound. Verify a real monitor and one supported virtual screen in Smooth. Change from Standard to Smooth and back while something moves. Watch for ten minutes and compare the delay in the statistics with the same Mac on its own network.

| Network | Standard and Exact | Smooth | Sound | Result |
|---|---|---|---|---|
| Same network, for comparison, with the same Mac, resolution, decoder and workload | | | | Not tested for this list |
| Tailscale, direct, by MagicDNS name and by IP | | | | Not tested |
| Tailscale, relayed | | | | Not tested |
| Another VPN with routes to the Mac's network, by private DNS and IP | | | | Not tested |
| A network that passes TCP 5900 and blocks UDP | Works | The statistics say that no video arrives. **Check connection** does not test video | None | Not tested on a network. The scripted Mac can hold its video back |

Smooth and sound need UDP to and from the ports that the Mac names, usually 5900 to 5902. A VPN with a small packet size is the likeliest reason for a picture that never completes.

Record the time to the first complete picture, the video and audio traffic separately, the decoder, loss, freezes, muting, sound by ear, any path change or reconnect, the observation interval and the method. Confirm that there is no persistent input lag and no queue that grows, compared with the baseline. Test a failed UDP stream without losing a working TCP picture, and a loss of audio only without restarting video. A failed route must not lower the requirements for the sign-in. Do not promise a bandwidth tier, do not report sound as heard from packet counts, and do not infer the type of VPN from the round-trip time.

### Permission without an account (N5)

This is not built. What is published shows neither how the Mac answers such a request nor any proof of which Mac it is, so it does not meet the trust rules. One [description](REFERENCES.md#what-others-saw-and-farpane-has-not-confirmed), which was read from Apple's programs and not seen on the wire, says that sign-in types 31 and 32 ask to observe and to control while **Anyone may request permission to control screen** is on. The reference Mac offers both types. They use the exchange of type 30, whose name and password the Mac ignores. That exchange proves neither side, so anyone between the two computers could answer. No source says that the Mac accepts encryption for such a guest.

What would have to come first is a report on what a real Mac does. Someone sits at a Mac with that option turned on, with the VNC password option off, while the probe records what the Mac sends. Use a dedicated setup and restore the previous setting afterwards. The report has to establish:

- whether an explicit guest request is offered, and how acceptance and refusal are communicated,
- which assurances about identity and encryption exist, and whether the Mac starts encryption,
- whether a cancelled request disappears,
- what happens with the option off, with nobody signed in, with a locked screen, on refusal, acceptance, timeout and loss of the connection, and with Screen Sharing and Remote Management separately if both are available.

Use no account and no retry with an empty password.

## 8. Not tested yet

| What | What stands in for it | What it needs |
|---|---|---|
| macOS 15 and 26, every gate and every check | Everything was tried on macOS 27 only | A Mac with each release. The release does not wait for them: what does not work there is fixed when someone reports it |
| Failure cases of Gate A (wrong proof, no SRP, no new key) on a real Mac, and exact pixel comparison in Exact | Scripted Mac. The frame matched by eye | A Mac that can be made to fail |
| Gate B with a slow network or a decoder slower than the Mac | Decoding slowed artificially | Such a network or PC |
| Gate C: an administrator signing in, the separate login, the Mac at its login window or locked | None | A second account and a Mac |
| Gate D: a laptop with integrated graphics, H.264 at smaller sizes, which decoder may be distributed | None | Such a laptop |
| Gate E: loss on a real network, refreshes at 1% loss, a still screen when the last packet of a change is lost, stand-ins followed by a refresh in one live stream | Loss simulated on the PC | A lossy network |
| Gate F: a stricter policy, other firewall products, whether the question can be avoided, two sessions with two real Macs | Two scripted Macs | Such a PC and a second Mac |
| Gate G: keys of two different Macs, and what makes a Mac replace its key | One Mac | A second Mac |
| A real slow network, such as a phone's hotspot | Emulated links | Such a network. Smooth should settle within seconds and not go back and forth |
| A real monitor above 3840 × 2160 | A virtual screen of 5120 × 2880 | A 5K or 6K monitor |
| An AMD card. It should decode through Direct3D 11 in 4:2:0 on Windows, and through VA-API on Linux | None | Such a card. The log should name the decoder and the colors be right |
| A graphics card or driver that really fails, also with a still screen | Injected decoder failures | A restart of the driver in a session |
| A laptop with integrated graphics, and Windows scaling at 150% and 200% | One PC at 100% and 125%, and a window of 1080 × 560 | Such a laptop. One session at 1080p should take at most 300 MB of memory, the picture be sharp, and the start window open above the taskbar with all of its buttons |
| Screens of 1366 × 768 at 125% (about 1093 × 614 logical pixels before the taskbar) and the work area above the taskbar at 125%, 150%, 175% and 200%, with New Mac, the saved Mac's settings, errors, menus and the connection check | The harness measured client sizes | Physical screens. A narrower layout would need a decision about stacking fields and scrolling secondary settings |
| Layer against tiles with integrated graphics, 150% and 200% scaling, dragging the window's edge, full screen, tearing, restart of the graphics driver, and a repeat on a PC without the reported hardware error | One PC | Such hardware |
| Slow drawing in the app's own window, with real video and with image tiles, and how full Smooth's queues are | The benchmark and the scripted Mac | Integrated graphics |
| Mixed frames while scrolling in Standard and Exact on a real Mac | None with the scripted Mac | A real Mac |
| A screen reader and Windows' accessibility settings: icon names, focus order, visible focus, disabled controls, high contrast, text scaling and reduced motion. GPUI cannot expose the disabled state directly, so check that Windows announces the other label. Tab and Shift+Tab should reach the same controls in reverse order, and Escape should return the focus to what opened the panel | None | A screen reader |
| Closer setting lines in a low window on Windows, seen by eye | A test measures them down to 1080 × 560 | A window of that size |
| The windows of the start view and the session on a real Mac at display scalings other than 125% | The scripted Mac | Such a display |
| The end of a session: the warning that a Mac may not be locked after the start window was closed, and a change of quality while a session ends | Scripted Mac | A real Mac, with a cable pulled |
| Settings that cannot be saved on a disk that is really full | A file that could not be written or replaced | A full disk |
| A power cut while the settings are saved | The order on Linux, as the kernel saw it in a test on 30 December 2026: written, flushed, then renamed. The copy of a damaged file was flushed before that. On Windows the same code runs, and nobody looked at the order there | A PC whose power can be cut |
| A start window that cannot open on a PC where the graphics driver really fails | A build that refused to open it. Windows' message box told that a Mac may not be locked, and asked about unsaved changes until it was answered | Such a PC |
| Password replacement and deletion when Windows Credential Manager refuses a write or deletion. Confirm that a failed deletion for one Mac stays actionable after another succeeds and after a restart | Tests inject faults through a memory keeper | An isolated test profile |
| The move of the saved Macs from `%APPDATA%\Farpane` | Its tests | The real folders |
| Reconnecting after a pulled cable or on a really bad network | The scripted Mac was stopped and paused | A network |
| A holding connection during a switch that fails, a real Mac that never confirms its video, and a Mac that refuses control | The scripted Mac plays all three | A real Mac |
| Whether the Mac still counts a Smooth connection that the network lost, so that Auto comes back in Standard | None | A real network loss |
| Logging in at the Mac's login window through Farpane, which may end the session | None | A logged-out Mac |
| The sound for longer than 6.6 minutes in Standard, and longer than some seconds in Exact | Smooth played for 20.5 minutes | A real Mac |
| The mark of a secret copy from a real Mac, and a password manager that sets no mark | Scripted Mac. KeePass on a real Mac sent no text | A password manager that sends the mark |
| Pictures on the clipboard with a real Mac and with this PC's real clipboard. It is not known whether a real Mac takes a PNG, and whether it sends the same picture back, which would replace the one on the PC | Scripted Mac and a test clipboard | A real Mac |
| A paste right after a copy with a really slow program | A read held back in tests | Such a program |
| The question before a copy of files is cut off | Scripted Mac | A real copy to a real Mac |
| Copies between two open windows in the real windows | The mark on the clipboard and the sessions are tested, each on its own | Two windows |
| The taskbar's list by a real right-click, and removing a Mac from it there | What Farpane writes to it and the start that a click makes were tried with scripted Macs | A person at a desktop |
| Whether dragging over the window empties the clipboard on Wayland. By its code, the GPUI in use forgets the clipboard's content once something was dragged over the window twice (GPUI [#1077](https://github.com/zed-industries/gpui/issues/1077), with a fix waiting in [#1248](https://github.com/zed-industries/gpui/pull/1248)) | None | A Wayland desktop |
| The cause of the second crash of the video tests, and of the next one in Intel's library | The error log | Catching the crash with `cdb` |
| Two Smooth sessions to two real Macs at once | Two scripted Macs that name the same ports | Two Macs |
| The desktop's shortcuts for the Mac on GNOME, and with a real Mac | KDE Plasma on Wayland with the scripted Mac | A GNOME desktop |
| Real-Mac checks from Linux, item by item | Ordinary use | [Section 6](#6-manual-checks-with-a-real-mac) |
| On Linux: upload to the graphics card and painting, the age of a picture at the frame that shows it, the cause of the slow moments, Smooth above 1920 × 1080 with 4:4:4 in the halving build, the limit of Standard and Exact with a faster source, and two pools at 3840 × 2160, with the software decoder or with sound | [Section 4](#4-linux) | A profiler, and a faster source |
| On Linux: a second machine, a real monitor and a real network, sound by ear, and native X11 | A headless session and XWayland | Such hardware and desktops |
| On Linux: sound over Bluetooth, a change of the output device, sleep, input methods, and turning **Remember password** off | None | A Linux PC |
| Logins to GNOME, KDE and X11 on a real screen, mixed scaling, several monitors, input methods, 4:4:4 on a card | Private sessions and containers | Real desktops and hardware |
| The .deb and .rpm on an installed desktop: menu entry, icon, `farpane://` links, double click | Containers | A desktop |
| What an installed Linux package shows when there is an update, and Ubuntu 26.10, Mint 27 and Pop!_OS 26.04 | None | Such systems |
| The portable zip on a memory stick and on another PC | Its folder was moved on one PC | A second PC |
| The installer with its license files on a clean Windows, and Windows' checks of the downloaded installer | None | A clean Windows |
| An update from a public feed over HTTPS | A feed on the same machine | A feed |
| Directory accounts, VPNs, Tailscale, asking for permission without an account | [Section 7](#7-environments-that-need-others) | Accounts, networks and people |
| The Mac's Force Quit window from **Press on the Mac**. Nothing showed on the watched monitor, and whether it opened on another is not known | None | A Mac with a known layout |
| Whether `sudo defaults write /Library/Preferences/com.apple.RemoteManagement RestoreMachineState -bool NO` stops the Mac from locking at the final disconnect | None | A Mac that was locked when Farpane connected |

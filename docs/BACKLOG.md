# Backlog

This file lists what Farpane is missing, what will not come, and the limits that stay. [SPEC.md](SPEC.md) describes what is built, and [TESTING.md](TESTING.md) records what was tried and what was not.

Two points are settled:

- **Nothing is installed on the Mac.** The Screen Sharing service of macOS captures and encodes, and Farpane can only ask for what that service offers.
- **Smooth stays on HEVC.** The Mac sends it in 4:4:4, so small colored text keeps its colors, and it repairs a lost packet with a small refresh instead of a whole new picture. A PC whose graphics card cannot decode 4:4:4 gets HEVC in 4:2:0, not H.264.

Some items came from looking at other projects. [REFERENCES.md](REFERENCES.md) names the main ones, and says what may be used of them.

**Size** is the kind of work. **S** is wiring or one part of the app. **M** is several parts, with new tests. **L** is a new subsystem, or protocol work that needs a real Mac.

In this file, the reference Mac is an M4 Pro on macOS 27.3, and the reference PC is a Windows 11 PC with an i7-13700K, an RTX 5080 and a UHD 770.

## To build

### Before the first release

The first public release waits for all of these.

#### A14. The first release and its update feed (S)

The release steps are built, as [SPEC.md](SPEC.md) section 8 describes. Merging release-please's pull request builds, signs, checks and publishes the release, so it is merged only on the day of the release. `installer\release-test.ps1` tries the scripts with small stand-ins. The steps have not run from beginning to end with real files, and no update has come from a public feed. The first version is 1.0.0. The addresses of the feed and of the release page, which other copies of Farpane open, contain the name of the public repository.

Done when 1.0.0 is out, its page opens without an account, and a build of it updates from the release after it.

#### A15. FFmpeg's source beside the release (S)

`installer\build.ps1` writes `Farpane-<version>-ffmpeg-source.zip` beside the installer, and the workflow puts the zip into the release. There is no release yet to offer it in. The GCC and MinGW-w64 runtimes that are linked in ask for notices only, so the zip holds neither their source nor object files.

Done when an installer built by `build.ps1` installs and plays Smooth, and the zip is offered beside it.

#### L6. The Flatpak on a real desktop (S)

The .flatpak is built with the other Linux files and is part of the release. [TESTING.md](TESTING.md) says what was tried in its sandbox. It has not been used on a desktop with a screen or with a real Mac. It does not update itself.

Done when it was installed on Fedora, and everything that the .rpm does works from it with a real Mac: files that are dragged both ways, the clipboard, sound, a saved password and **Find Macs**.

Flathub is a later question. It wants a project with a history of releases and a build from source, accepts no manifest that an AI helped to write, wants to know which code an AI wrote, and asks for a reason for each wide permission. Reading the home folder is one. The way around it is the desktop's file transfer portal, which GPUI does not use.

### After the first release

The items are in the suggested order.

#### A17. Farpane in the Microsoft Store (M)

The package is built and was tried ([TESTING.md](TESTING.md)), and [MICROSOFT_STORE.md](MICROSOFT_STORE.md) has the steps and the texts. The name is reserved. Missing is the submission, which waits for the public repository and its first release. Microsoft's testers may ask for a Mac to connect to, and there is none to give them.

Done when Farpane is in the Store, a copy from there connects to a real Mac, and a second version from there keeps the saved Macs, the passwords and the taskbar's list.

#### D27. Check this PC (M)

Farpane tries small samples of video as a connection begins (P4), and the check of a connection covers neither decoding nor sound.

Done when a button says, without a Mac, which graphics card or program decodes 4:4:4 and 4:2:0 on this PC and whether sound can play. It does not promise a speed, and it says what it could not find out.

#### D28. Copy a summary of a session (S)

The diagnostics file has everything, but it takes the latest statistics, which can be those of another window.

Done when a button copies a few lines about this session: the quality asked for and used, why it changed, the decoder, the size, the pictures, the delay and the gaps in the sound. The summary has no names, addresses or contents, and two sessions at once each give their own.

#### D9. Pinned Macs, and going to another open one (M)

Each Mac shows when it was last connected, the list on the taskbar icon has the latest first, and each open Mac has a window of its own.

Done when pinned Macs come first, and the bar lists the open Macs and brings the chosen window to the front.

#### B10. Own key mapping (M)

There are two presets and a switch for terminals. GPUI tells neither a key's position, nor left from right, nor media keys. The keyboard hook that handles the Windows key and Alt+Tab could, but then every key would have to go through it.

Done when each modifier can be changed alone, left and right apart, Alt can be Command, and media keys reach the Mac.

#### D10. Own keyboard shortcuts for Farpane (M)

The shortcuts are fixed: Ctrl+Alt with Enter, I or Home. Ctrl+Alt+Break does nothing.

Done when each can be changed or turned off, no two can be the same, and one way out of the Mac's window always stays.

#### C13. Back to video without connecting again (L)

If Smooth's video stops, the session ends and Farpane connects again. It should be possible to keep the connection: stop asking for video, which brings the ordinary picture back, and offer the video again later. This has to be tried first on a real Mac with UDP cut off and TCP alive.

Done when the picture goes on over the same connection and the video comes back with no new sign-in. It must never show the Mac's own screen in place of a virtual screen without asking, and it must never work against the sound's connection, which uses the Mac's one place for Smooth.

#### C14. Two virtual screens side by side (L)

There is one virtual screen. Two are reported to be possible, each with its own video, the second over UDP port 5902. This has not been tried with Farpane, and it goes against the rule of one virtual screen at a time.

First, `farpane-probe` has to get two different pictures from a real Mac for ten minutes, with input on both, and the Mac's own monitors have to come back afterwards. Only then is it built, first in one window and then in two. If the Mac refuses the second screen, one stays.

#### C5. All monitors at once (M)

One monitor shows at a time, with switching in the session.

Done when all of the Mac's monitors show in one window, or each in its own window on two monitors of this PC.

#### C8. Draw on the right graphics card (M)

The setting for the video decoder only chooses what decodes. The default card of Windows always draws, and that is normally the one with the main monitor. On a PC with monitors on two cards, such as NVIDIA and Intel, Windows has to copy each picture across when the window is on the second card's monitor. Farpane should find the card of the monitor that the window is on, draw there, and change when the window moves, without a setting. Measure first whether this saves enough to notice.

This needs a PC with a second monitor plugged into the mainboard. It is done when the Task Manager shows the right card drawing, and moving the window between the monitors loses no picture.

### Linux

The application builds and runs on Linux, and [SPEC.md](SPEC.md) section 7 describes what it does there. The first release has its files as a preview. L1 says what has to be done before it is more than that.

#### L1. Farpane for Linux is no longer a preview (L)

Farpane for Linux is a preview. It comes as an AppImage, a .deb, an .rpm and a .flatpak. It has had ordinary use with a real Mac, but no run by a list.

Done when L4, L7 and L8 are done, with their evidence on GNOME and KDE Plasma and with a real Mac.

#### L4. The clipboard can stop the window (M)

On Wayland, GPUI waits up to 4 s on the window's own thread for the program that holds the clipboard, and Farpane reads that way while the clipboard is shared. With a program that never answers, measured on KDE Plasma, the Mac's window is held up for 4 s each time it gets the focus. This needs a program that hangs while it holds the clipboard, which has not been seen in ordinary use.

Done when such a program holds the window up for 0.3 s at most, and is not asked again until the clipboard changes.

The decision of 30 December 2026 is to wait for GPUI. These ways are ruled out or set aside:

- A changed copy of GPUI is ruled out.
- A second `wl_data_device` over GPUI's connection does not work with GNOME, by its code: it keeps one for each program, so GPUI would hear of no new copy and would lose files that are dragged.
- KDE has `zwlr_data_control_manager_v1`, which GNOME does not have, and a fix for KDE alone is not wanted.

GPUI's issue [#1048](https://github.com/zed-industries/gpui/issues/1048) is about the same read, and [Farpane's case is described there](https://github.com/zed-industries/gpui/issues/1048#issuecomment-8199722290). What the issue asks for, a limit of 4 s and a limit in bytes, would not be enough: the read has to leave the window's thread, or give up much sooner. GPUI has `read_clipboard_async`, but on Linux it still waits. Once it does not, Farpane can read that way. Look again with each new version of GPUI.

#### L3. Smooth where more than 1920 × 1080 is shown (L)

One thread copies, converts and cuts each picture on the processor. That takes 20 to 25 ms at 2560 × 1440 and 42 to 49 ms at 3840 × 2160, and a picture may take 16.7 ms. Through VA-API, the copy back from the card is too slow at 3840 × 2160 as well: 23 ms for each picture, of which the driver's own copy is 11 ms, and 7 ms more to sort its colors. So the picture would have to stay on the card, or be copied by a thread of its own, and GPUI has no way to take such a picture on Linux. It is for the maintainer to decide whether such screens have to be smooth on Linux.

Done when Smooth reaches 57 pictures a second at 2560 × 1440, measured as in [TESTING.md](TESTING.md).

#### L7. A real Mac from Linux, item by item (M)

Most of Farpane for Linux was tried only with the scripted Mac, which cannot show where a real Mac differs. This needs a Linux PC and a real Mac.

Done when every line of the list in [TESTING.md](TESTING.md) has a result, on Wayland and with X11, and the failures are fixed or listed here.

#### L8. Real desktops and installed packages (M)

Much was tried only in containers or in a desktop session without a screen. This needs PCs with real screens. Open are:

- a login to KDE Plasma, and to a desktop that runs on X11;
- GNOME with a screen, with display scaling, mixed scales and several monitors;
- input methods, such as those for Chinese and Japanese, and the touchpad's gestures;
- keyboard access, screen reader names, contrast, text scaling and reduced motion;
- sound over Bluetooth, a change of the output device, sleep, and ten minutes of playback;
- keeping the PC awake, the desktop's shortcuts and the question about unsaved changes on GNOME;
- the user's own keyring on an installed GNOME or KDE desktop, also while it is locked;
- the .deb and the .rpm on an installed desktop, with the menu entry, the icon, `farpane://` links and a double click;
- Ubuntu 26.10, Linux Mint 27 and Pop!_OS 26.04 as installed systems.

Done when each has a result in [TESTING.md](TESTING.md).

#### L9. Other graphics paths (S)

AMD cards take the same VA-API path as Intel and were never tried, and no card has decoded 4:4:4 on Linux. This needs an AMD card and a card that decodes 4:4:4.

Done when both show the right colors and the statistics name the card, or Farpane falls back to the processor and says so.

#### L10. Window and performance tests that can be repeated (M)

`tools\try-window.ps1` drives the windows on Windows only, the CI runner for Linux has no desktop, and the scripts of the Linux performance measurements are not in the repository. Those measurements also leave out the age of a picture at the frame that shows it, the cost of the upload to the card, and 4:4:4 above 1920 × 1080.

Done when the repository has a script that clicks, types and takes pictures in Farpane's windows on Linux, with the safeguards of `try-window.ps1`, and the scripts that repeat the measurements, including the three that are left out.

#### L11. Unusual file names (S)

Tests on Linux cover permissions, links and files that another program holds open. They do not cover names that differ only in case, names in different Unicode forms, or very long names. The length of a received name is counted in UTF-16 units, as Windows counts, while Linux counts bytes. By the code, a very long name outside ASCII can therefore be refused.

Done when tests cover these names and each arrives, or is refused with a clear message.

#### L12. Pictures from the Mac's clipboard (M)

Pictures on the clipboard go from the PC to the Mac only.

Done when a picture copied on the Mac can be pasted on the Linux PC.

#### L13. The Mac's pointer shape (M)

The pointer keeps the desktop's arrow, also where the Mac sends another shape, because GPUI cannot show a pointer of any shape on Linux.

Done when the pointer takes the Mac's shape on Wayland. Whether the same can be done on X11 has not been looked into.

Farpane already speaks to the desktop over GPUI's Wayland connection, in `wayland.rs`. The same way may give the pointer any shape (L13, on Wayland), put a picture from the Mac on the clipboard (L12) and tell which copies are passwords. None of that has been tried.

### Connections and access

[SPEC.md](SPEC.md) section 6 has the rules. These items need Macs, networks and people that are not available yet, and the VPNs come last.

| ID | What | Where it stands | Needs | Size |
|---|---|---|---|---|
| N5 | Asking for access without an account | Not built. What is published shows neither how the Mac answers nor any proof of which Mac it is, so it cannot meet the trust rules. | A test Mac with a consenting person at it | L |
| N8 | Directory accounts on managed Macs | Not tested. The matrix and the steps for an administrator are in [TESTING.md](TESTING.md). | A managed Mac and a directory | M |
| N9 | Tailscale and other VPNs with Smooth, Standard, Exact and sound | Not tested, and neither is the list of Macs that **Find Macs** gets from Tailscale. The matrix is in [TESTING.md](TESTING.md). | The VPNs and a second network | M |

### Small extras, when one is missed

| ID | Feature | Where it stands | Size |
|---|---|---|---|
| D2 | Zoom for each monitor | There is one zoom for each Mac. | S |
| D3 | Full screen as it was last time | A setting for each Mac opens it in full screen. The button in the session does not change that setting. | S |
| D4 | Choosing the monitor for full screen | Full screen uses the monitor that the window is on. | S |
| D5 | Tabs for several Macs | Each Mac has one window. | M |
| D6 | Minimize to the tray | Missing. | S |
| D7 | Start with Windows | Missing. | S |
| D8 | Notification when a connection is made or lost | Only the window shows it. | S |
| D12 | A sign that the clipboard is shared, and when it last worked | The menu shows what is allowed, and a message says if text was left out. | S |
| D13 | Own times for giving up and for trying again | Fixed: 5 s for each address, then new tries after 1, 2, 4, 8 and 15 s. | S |
| D14 | The back and forward buttons of the mouse | They are ignored. | S |
| D16 | Waking a sleeping Mac over the network | Missing. It can fail over Wi-Fi and never opens a closed lid. | S |
| D17 | Shared folders over SMB | Missing. Files can be dragged both ways. | M |
| D18 | Updating the area around the pointer first | Not looked into. Smooth always sends whole pictures, so it could only help Standard and Exact. | M |
| D20 | A second start with only `--picture`, `--screen`, `--full-size` or `--stats` | It does nothing if the start window is open, as it names no Mac. | S |
| D21 | Dragging files from the Mac straight into a folder of Windows | The files go to Downloads. GPUI cannot begin a drag to another program on Windows. | M |
| D22 | Browsing the Mac's folders over SFTP | Missing. It needs Remote Login on the Mac. | L |
| D24 | Logging in separately while someone else uses the Mac | Farpane only asks that person. | M |
| D25 | **Remember password** off where Windows cannot keep it | It can still be turned on and does nothing, and Farpane says so. | S |
| D29 | Windows on ARM | Only x64 is built. It needs FFmpeg for ARM and such a PC to try it on. Linux on ARM waits for demand and a test machine. | L |
| D30 | Other languages | English only. | M |
| D31 | Live preview in the start window | Each screen shows a landscape. Show a live preview of the viewed screen only while connected. Keep it in memory, never save it to disk, and restore the landscape as soon as the connection ends or the screen changes, until a new picture arrives. | M |

### To try on other hardware

| ID | What to try | Done when | Size |
|---|---|---|---|
| T1 | A real 5K or 6K monitor. A virtual screen of 5120 × 2880 pixels worked on 25 December 2026, without such a monitor. | It runs for ten minutes without wrong areas. | S |
| T2 | An AMD card on Windows. It should decode through Direct3D 11 in 4:2:0. | The log names Direct3D 11, and the colors are right. | S |
| T3 | A real slow network, such as a phone's hotspot. Only emulated ones were tried. | Smooth settles within seconds and does not go back and forth. | S |
| T4 | A graphics card that really fails. In sessions with a real Mac, each decoder was made to report a failure, and the picture came back within 0.1 s, or 0.7 s when Intel had to start first. The driver itself never failed, and something on the screen always moved. | Restarting the graphics driver in a session (Win+Ctrl+Shift+B) brings the picture back, also with a still screen on the Mac. | S |
| T5 | Mixed frames while scrolling, in Standard and Exact. The scripted Mac shows none. | None are seen on a real Mac. | S |
| T6 | A laptop with integrated graphics, and Windows' scaling at 150% and 200%. Only one PC, at 100% and 125%, was used, and no screen as low as the smallest window of 1080 × 560. | One session at 1080p takes at most 300 MB of memory, the picture is sharp, and the start window opens above the taskbar with all of its buttons. | S |
| T7 | A Mac with macOS 15 and one with macOS 26. Farpane was tried on macOS 27.3 only. The first release does not wait for this: what fails there is fixed when somebody reports it. | Sign-in, picture, input, sound and a virtual screen have a result on each. | M |
| T8 | A crash in Intel's driver. Its control library was unloaded while a thread of the driver was still in it, which ended a test run once. A second crash of the video tests left no entry in Windows' error log. Farpane keeps the library loaded, and nothing proves that this is enough. | The next crash is caught with `cdb` and its cause is known. | S |
| T9 | Two real Macs at once, each in Smooth. Two scripted Macs that name the same ports work. | Both sessions show their picture and take input. | S |

### Speed and tidying

What these would gain is estimated from reading the code. None was measured.

| ID | What | Where it stands | Size |
|---|---|---|---|
| P1 | Video converted straight into the tiles when a whole tile changed | It is converted into one image first, then copied into the tiles (`video.rs` and `tiles.rs` of `farpane-canvas`). | S |
| P2 | One staging frame reused for frames that come back from the graphics card | `ffmpeg.rs` makes one for each. | S |
| P3 | More conversion threads at 3840 × 2160, or threads that wait between pictures | A few threads are started for each picture. | S |
| P4 | Finding out what this PC decodes away from the window's thread | It is asked as a connection begins (`link.rs`). | S |
| P5 | Waiting on the UDP sockets instead of looking every 500 µs | `udp.rs` of `farpane-session` looks, sleeps and looks again. | S |
| P6 | No drawing while the window is minimized | Not looked into. | S |
| P7 | The VA-API route in a file of its own | It is in `ffmpeg.rs`. | S |
| P8 | The scripted Mac's check of the receiver report, also once the client has left | The check is relaxed then, as the client can close before its video thread sent the first report for a new offer. That cause is not confirmed, and binding the socket early did not help. | S |
| P9 | The Linux FFmpeg without nvdec | `installer/linux/ffmpeg.sh` enables `--enable-nvdec` and the `hevc_nvdec` hardware decoding, which look unused, as NVIDIA decodes with `hevc_cuvid`. The Windows build has neither. Not tried on Linux. | S |

## Proposals

Nothing here is decided.

- Show beside a saved Mac that the search of the network found it, without claiming that Screen Sharing works there.
- Give each saved Mac a color or an icon, so that Macs are easy to tell apart without stored pictures of their screens.
- Add the time until the first picture shows to the session summary (D28).
- Compare Farpane with other clients on the same PC, Mac, resolution and network before claiming that it is faster.

## Left out

These were decided against. The reasons are kept so that nobody builds them again.

| What | Why not |
|---|---|
| Several addresses for one saved Mac (N4) | It only saves a second entry in the list, and it made saving a Mac and signing in complicated and a source of faults. **Duplicate** a Mac to reach it at another address. [SPEC.md](SPEC.md) section 6 says what it would take to bring this back. |
| Automatic switching between those addresses | Farpane recognizes the account and not the computer, so it could go to a copy of the Mac by itself. |
| Protection of passwords with Windows Hello | Out of scope. The current credential store stays. |
| Built-in SSH tunnelling | Farpane uses the user's existing network routes and does not manage tunnels. |
| Invitations by Apple Account | Out of scope. Attended access (N5) would use the Mac's permission request. |
| Older Mac authentication without SRP | Sign-in with an account requires SRP on every route. |
| Traditional VNC passwords | There is no shared VNC password and no automatic fallback for sign-in. A VNC link only supplies an address. |
| A proprietary cloud relay | Connections stay direct, over the user's existing networks. |
| A macOS client | A Mac already has Apple's Screen Sharing app. Macs are the remote hosts. |
| Leaving out copied passwords on Linux, as on Windows | A password manager marks its copies, but GPUI does not tell of the mark on Linux. Reading it needs a changed copy of GPUI's `gpui_platform_linux`, about 18,000 lines, to be redone and tried again at every upgrade. Sharing is off at first, and the choices that send to the Mac say that copied passwords go too. This can come once GPUI tells of the mark. |
| Holding back every further paste after a copy that cannot go | Farpane pastes nothing at the first press and says why, and that pressing again pastes the Mac's older copy. That warning is enough, and the way to the Mac's own copy stays open. |
| H.264 | The Mac also sends HEVC in 4:2:0, which far more cards decode. HEVC recovers better from lost packets: with 0.1% lost it showed 18 to 26 pictures a second, against 14. |
| AV1 or VVC | They would need a program on the Mac, as no way to ask the Mac's service for them is known. The reference Mac only decodes AV1 in hardware. |
| Four strips below 8.9 million pixels | At 3840 × 2160 the Mac then sends about 100 frames a second instead of 57, but they need far more decoding, and a loss cannot be mended with a small refresh. |
| Fewer pixels or pictures on a slow network | At a limit of 8 Mbit/s the Mac still sends about 57 pictures a second with readable text. |
| Keeping a picture on the graphics card between decoding and drawing, on Windows | It would save about 2 ms for each picture, on NVIDIA only. |
| A setting for the speed of a double-click | Farpane sends the click count, so Windows' own setting applies. |
| A clipboard history | Windows has its own, with Win+V. |
| A relative pointer | It is for games, and Farpane is for desktop work. |
| Changing the resolution of the Mac's own monitor | No message for it is known. A virtual screen can have any size. |
| Turning off the Mac's monitors alone | Only a virtual screen does that. |
| This PC's microphone and webcam on the Mac | Apps on the Mac need a device to choose, and every tool that was found installs a driver or a browser extension there. Decided on 26 December 2026. |
| This PC's folder as a drive on the Mac | No message of Apple's for it is known, and dragging files is enough. Decided on 26 December 2026. |
| Keeping a closed MacBook awake | Screen Sharing offers no way to do it. |

## Known limits

### The Mac and the session

- **A change of the user at the Mac ends the session.** The Mac reports it, and whoever is there then has not agreed to be watched. Logging in at the Mac's login window through Farpane may end the session in the same way, which has not been tried.
- **The Mac may lock at the final disconnect** if it was locked when Farpane connected. macOS does this itself. Running `sudo defaults write /Library/Preferences/com.apple.RemoteManagement RestoreMachineState -bool NO` on the Mac should turn it off, which has not been tried.
- **Smooth shows the main monitor only.** The other monitors go over Standard or Exact, with the sound over a second connection.
- **The sound beside Standard and Exact can cost 10 to 35 Mbit/s** while much of a large screen moves, as the Mac also sends the unseen video, which has a least quality. A lower limit changes nothing (measured on 26 December 2026). Whether the Mac would send that video smaller has not been tried.
- **A lost last strip stays.** If the whole last strip of a large screen is lost and the bottom of the screen then stays still, that quarter is out of date until something changes there. The Mac's reports count the packets of the first strip only (measured on 25 December 2026 at 5120 × 2880), so they cannot show the loss. Guessing would ask for a large keyframe whenever something small changes at the top of the screen.
- **Keys and the mouse wait while a large picture is copied to the Mac,** as everything goes over one connection in order. A screenshot of a few MB takes a moment on a slow network.
- **Force Quit under Press on the Mac** showed nothing on the monitor that was watched. Whether it opened on another monitor is not known.

### Clipboard

- **A change of the clipboard drops a waiting paste,** also when a program writes one copy in several steps or a tool rewrites copies. Nothing is pasted, and the user presses again.
- **A copy made from the Mac's menus cannot be seen.** After a copy on the PC that could not be sent, the first paste can therefore be held back once without need.
- **On Linux, a failed read looks like an empty clipboard,** as GPUI does not tell them apart, so the paste is not held back there.

### Windows PCs

- **Intel's decoder is slow after a pause.** If no picture came for about 0.3 s or longer, it sometimes takes 200 to 500 ms for the next one (seen on the reference PC's UHD 770, beside an NVIDIA card). NVIDIA takes 7 to 9 ms, and Automatic prefers it, so this meets PCs with Intel alone, or where Intel is chosen. It is not known whether it also happens where Intel's graphics draw the window. Keeping the decoder awake with small work has not been tried, and would cost power.
- **Graphics drivers keep some memory.** Over 240 rounds of each kind of video, measured on 26 December 2026, NVIDIA grew by about 0.03 MB and Direct3D 11 by 0.1 MB a round, with no handle left open. Intel grew by about 0.25 MB a round and slowed down, but its run ended after 139 rounds. There is nothing to fix unless a long session shows more.
- **No limit in bytes for video that waits for the decoder.** Only the number of pictures is limited, to 60. No trouble has been seen.
- **A very low or narrow window can need scrolling** in the settings of a session.
- **GPUI cannot tell a screen reader directly that a control is disabled.** Whether the label that stands in for it is announced has not been checked.

### Linux

- **The desktop decides where a window opens** on Wayland. On X11, KDE does too, as GPUI does not mark the remembered place as the user's wish. Size and full screen come back on both.
- **Super and the desktop's shortcuts stay with the desktop on X11.** They reach the Mac from the toolbar.
- **A window cannot stay above all others.** Wayland has no such request, and GPUI offers none for X11.
- **The desktop decides whether the PC may sleep.** Farpane asks the desktop to start no screen saver while a Mac's window is visible.
- **Dragging over the window may empty the clipboard on Wayland.** By its code, the GPUI in use forgets the clipboard's content once something was dragged over the window twice. This has not been tried with Farpane. GPUI knows of it ([#1077](https://github.com/zed-industries/gpui/issues/1077)), and a fix waits there ([#1248](https://github.com/zed-industries/gpui/pull/1248)).
- **A button can stay lit** if the pointer jumps from it straight out of the window. This is probably caused by GPUI and has not been looked into.
- **Unsaved changes can be lost** if the display server ends while the settings cannot be written, or if no window can open, no notification service answers and saving fails for a whole minute. Farpane writes this to its log.
- **The folder of a downloaded update can be swapped** between the check and the installation by someone who may rename what is beside the AppImage. The same person can replace the AppImage itself, so this gains them nothing. A folder `.Farpane-update` with mode 0700 that the user made there counts as Farpane's.

# Farpane specification

This document says what Farpane does, what it must never do, and why. It governs product behavior, the rules for trust and safety, and the way updates and releases work. Where the program and this document disagree, one of the two has a fault.

[ARCHITECTURE.md](ARCHITECTURE.md) says how Farpane is built, including the protocol details. [TESTING.md](TESTING.md) records what was tried, on which equipment, with which result, and what was not tried. [BACKLOG.md](BACKLOG.md) lists what is missing and what will not come. [REFERENCES.md](REFERENCES.md) names other projects that were looked at, and what may be used of them.

The words must, must not and should state requirements. The following terms are used throughout:

| Term | Meaning |
|---|---|
| The Mac | The computer that is controlled, through Apple's built-in Screen Sharing service |
| This PC | The computer that Farpane runs on |
| The user | The person who uses Farpane |
| The maintainer | The person who decides about releases and dependencies of the project |
| Session | One signed-in connection to a Mac, with its picture and input |
| Smooth, Standard, Exact, Auto | The four picture modes, as the app names them ([section 4](#4-modes-picture-and-sound)) |
| Virtual screen | A display that exists on the Mac only for the session |
| Gates A to G | The first tests against a real Mac, described in [TESTING.md](TESTING.md) |
| The reference Mac | An M4 Pro on macOS 27.3 |
| The reference PC | A Windows 11 PC with an i7-13700K, an RTX 5080 and a UHD 770 |

## Contents

1. [Product](#1-product)
2. [Requirements](#2-requirements)
3. [User experience](#3-user-experience)
4. [Modes, picture and sound](#4-modes-picture-and-sound)
5. [Session and trust rules](#5-session-and-trust-rules)
6. [Finding and reaching a Mac](#6-finding-and-reaching-a-mac)
7. [Linux](#7-linux)
8. [Updates, versions and releases](#8-updates-versions-and-releases)

## 1. Product

### Purpose

Farpane is a desktop client, written in Rust with GPUI, for controlling a Mac from Windows and Linux. It gives someone who works on such a PC the experience of opening Windows' Remote Desktop Connection, choosing a saved computer and getting straight back to work. The user should be able to read fine text in Xcode, use familiar shortcuts, copy a build error into a local editor and switch to full screen without losing their place.

Farpane connects through Apple Screen Sharing over RFB. Nothing is installed on the Mac, and there is no Farpane daemon, account or relay. It borrows the connection dialog, saved settings, resource controls, keyboard routing and unobtrusive full-screen bar from Windows Remote Desktop.

The Mac decides which desktop and login choices exist. Connecting to a shared console can expose activity to someone who is sitting there.

### Not planned

Windows hosts, general-purpose VNC compatibility, a mobile interface, sync, background agents, analytics and a hosted service are not planned. There is no RDP server on the Mac, and no promise of private sessions, RemoteApp, a gateway, or redirection of drives, USB devices, printers, smart cards, microphones and cameras. Curtain mode needs Remote Management rather than Screen Sharing. [BACKLOG.md](BACKLOG.md) lists single features that were left out, with their reasons.

## 2. Requirements

### Supported systems

Farpane is under the MIT license.

| System | State |
|---|---|
| Windows 11 x64 | The reference implementation. The installer is per user and needs no admin rights |
| Linux x86-64 | A preview for Wayland and X11, where some parts are missing ([section 7](#7-linux)) |
| macOS as the client | Not planned. A Mac already has Apple's own Screen Sharing, so a third client would add a graphics stack, an input model, a package and test machines for little gain |
| The Mac that is controlled | Apple silicon on one of the last three macOS releases, currently 15, 26 and 27. Only macOS 27.3 was tried |

A release does not wait for the macOS releases that were not tried. Problems there are fixed when they are reported. The oldest supported release is dropped when a new one ships. Intel Macs are not supported.

### Setting up the Mac

Apple's [host setup](https://support.apple.com/en-sg/guide/mac-help/mh11848/mac/1000) is System Settings → General → Sharing → Screen Sharing → **Allow access for** the intended account. Farpane should recommend the smallest access that works:

- Screen Sharing rather than Remote Management.
- **Only these users**, with just the intended account.
- Both extra options off: asking for permission to control the screen, and VNC viewers using a password.
- A private route, such as a LAN or a VPN.

Farpane must never guide users to expose port 5900 publicly.

## 3. User experience

### Connecting

#### When things are saved

A new Mac joins the list when the user has Farpane look for its screens, or once the Mac has let the user in. Later changes to it are kept at once.

Its password is kept only with **Remember the password** on, and it is removed when that is turned off or the Mac is deleted. A typed password is kept only once the Mac has let the user in with it, whether to look for its screens or to connect. Until then, the password that was kept before stays.

A kept password belongs to one address and user. After either is changed it is not used, and it counts again once the change is undone. A password that was kept by a version without this rule is not used either: Farpane says why and asks for it once more.

#### Changes during a session

Changes made in a session apply to that session only. The exceptions are the zoom, what Ctrl with the wheel does, and the place of the Mac's window, which are remembered for the Mac.

Each change records only what the user changed, and applies to what is saved by then. The last change to a setting therefore counts, whichever window made it, and it never touches another setting or another Mac. A Mac that was deleted stays deleted, also while its window is open.

What the user sets while Farpane connects is saved. The window that then opens has the new name, zoom, place and keys, and the rest counts from the next connection.

### Start window

#### Screens of a saved Mac

The start window never shows a screen that the Mac has not reported since Farpane started. A saved Mac with a saved password is asked for its screens as soon as it is shown, and the window says **Signing in…** meanwhile. If it cannot be used, the line under the screens says why, once and nowhere else.

A Mac that did not answer is asked again when it is chosen or when the window becomes active, and **Sign in to find screens** asks at any time. That name says that it uses the password, which **Check connection** never does. A Mac that refused the sign-in is not asked again by itself, as that may count against the account. Looking for screens never asks the person at the Mac for consent. Changing the address or the user forgets the answer. A look at a new Mac saves it, as the user pressed the button for that.

#### Without a saved Mac

Without a saved Mac, the window shows the stage with two outlined screens that stand in for real ones, and **Not connected** under them. Only **Find Macs** and **Add a Mac** are there to press, right below, and all of this is in the middle of the window.

The sign-in of a new Mac opens only from there, or when a link, a file or the command line names a Mac. Escape and the cross beside **New Mac** lead back.

#### With saved Macs

The Mac's name and the names of the others stand at the top, its screens below, and under them what is set most often: the quality, sound, full screen and view only. Saved Macs have names, and Ctrl+F finds one by name or address.

**All settings** slides up and makes the screens smaller, so that every setting is in sight without scrolling, also in the smallest window of 1080 × 560. At 125%, a 1366 × 768 screen has about 1093 × 614 logical pixels before the taskbar is subtracted. The check on a physical laptop is still open ([TESTING.md](TESTING.md)). A narrower window would have to hide or scroll settings.

Each setting is one line: its name on the left, and on the right a switch, a field, or the chosen one of a few, which a drop-down lists. The two ways to share text are one choice, and so are the speed and the direction of the mouse wheel and of the touchpad.

**More** has **Duplicate**, **Share** and **Delete**. **Duplicate** makes a second set of settings, or a way to another address. The screens that are saved with a Mac serve only the comparison after a virtual screen.

A virtual screen needs Smooth, so choosing one turns Smooth on, and choosing another quality leaves the virtual screen. It can have one of twelve sizes, or any size from 1280 × 720 to 3840 × 2160 points in steps of 40, with two pixels to a point where that stays within 5120 × 2880 pixels. On the reference Mac, the sizes of Apple's viewer were tried, and odd ones such as 1733 × 977.

The app has a light and a dark look.

#### Preview of a screen (planned)

A live preview in the start window is planned and not built (D31 in [BACKLOG.md](BACKLOG.md)). When it is built, the landscape must stay until a live picture arrives for the screen being viewed. The preview must be kept in memory only, discarded at once on disconnect or on a change of screen or session, and never saved to disk.

### Failures

While it connects, the window names the current step, offers **Cancel** throughout, and keeps the entered address on failure. It gives specific remedies for an unreachable host, Screen Sharing that is disabled or blocked, an incompatible or missing SRP sign-in, unsupported video, unavailable UDP, and another viewer that already holds the Mac's one Smooth stream. Farpane must not infer a disabled service from a timeout alone. An unknown name is told apart from a Mac that does not answer.

A Mac gives no reason when it refuses a sign-in, and a missing Screen Sharing or Remote Management permission looks the same as a wrong password. Farpane uses one message that covers both and links to the host access settings. A refused sign-in, a Mac that cannot be reached and a sign-in that is not supported each have their own message, which says what to check.

In a session, Farpane tells a sleeping display, a silent Mac and a lost connection apart. A Mac that cannot be reached may be asleep or off, which cannot be told apart. A lost connection is tried again by itself, with a countdown or at once by hand, with the same mode, screen and zoom ([rule 6](#rule-6-reconnecting-after-a-failure)). If connecting again fails, the window offers to try once more.

#### Diagnostic feedback

Farpane reports a network stall, a decoder backlog, a software fallback or an unavailable mode only when the corresponding component supplies evidence. An unfinished check leaves the later stages unknown. The frequent controls of a Mac stay beside its screens. Application preferences are grouped by purpose, so that appearance, decoder choice, support and version information are easy to tell apart. The interface says that a choice of decoder takes effect on the next connection, and keeps the difference between the chosen decoder and the route actually used.

### Taskbar

On Windows, a right-click on Farpane's icon in the taskbar lists the Macs that were connected before, the last one first. A click connects to one at once, or brings its window to the front if it is open. If something is missing, such as the password, the start window asks for it. A Mac that the user removes from that list returns once it is connected again, and a deleted Mac leaves it.

The list holds the name and ID of a Mac, and neither its address nor its user. A Mac without a name is called "Unnamed Mac" there. Windows shows nothing there if its setting for recent items is off.

### One Farpane for each settings folder

Only one Farpane runs for each settings folder, as two would overwrite each other's list of Macs. A second one hands its command line to the first over a named pipe and ends. Other PCs cannot reach that pipe, and other users of this PC cannot write to it. On Linux a lock on a file in the settings folder says which one is first, and a socket beside it takes the command line of a later one.

- The first one keeps the pipe for as long as it can write the settings, and no other one opens until then.
- If it does not answer within 5 seconds, the second one says so and goes on waiting. It ends once it is answered or the user closes the message, and it asks for nothing twice.
- If the first one ends without an answer, the second one takes over.
- A Farpane that Windows gives no pipe does not open, and says so, as nothing would keep a second one from writing the settings too.

What a second one asks for closes an open question, such as whether to delete a Mac. A Mac is only ever deleted by the ID that the question was about.

### Closing the start window

Closing the start window loses nothing: whatever a session finds out or changes is saved, compared and told as if the window were open. What the user has to know then opens a start window again.

Farpane ends with its last window, but not before three things:

1. Each session has to say whether it could lock its Mac. That takes 3 seconds at most, and after 10 seconds without an answer the Mac counts as not locked.
2. The monitors are compared after a virtual screen, which is a sign-in of its own, for up to 30 seconds.
3. Each warning has to have been shown.

A warning stays, however many start windows come and go, until the user closes it, connects from the start window, or opens that Mac again. Macs that may not be locked are told in one sentence, before anything else. Only what an earlier start window has shown already comes after the rest, so that each start window that comes back by itself tells something new.

#### If the start window cannot open

Farpane keeps saving changes while a Mac's window remains open. A message lists all unseen warnings: Windows' message box, or on Linux a critical notification of the desktop that does not expire. Closing it acknowledges them.

If writing the settings fails at shutdown, a second message offers to retry. Only an explicit No skips the final save. On Linux its two buttons are **Try again** and **Close without saving**, and a notification that is closed without either is shown again, three times in all.

Each new warning or retry gets at most one automatic attempt to open the start window and one fallback message box. If neither can be shown, Farpane logs the failure without names. On Linux that happens without a notification service and, for the question, with a service that shows no buttons; the text then goes to the error output. While a Mac's window remains open, undelivered warnings wait for the next start window.

When no windows remain and nothing could ask about unsaved edits, Farpane tries the save again every 3 seconds for about a minute, ends as soon as it works, and ends after that minute. If the disk still refuses the write then, unsaved edits are lost.

### Text and menus

Both windows show one label for each control, and what it does is its tip. The tip of a choice in a menu is beside the menu, so that it covers no other choice, unless the window is too narrow for that. Settings that do not apply are not shown: the network limit appears only where Smooth can run, and **Every pixel** only where it cannot. The screen switcher shows once there are two screens to choose from.

### Motion

The same kind of thing always moves the same way, in both windows. Buttons draw in a little when pressed and their icons move once under the pointer, a mark slides to what was chosen, and everything that opens over a window comes and goes the same way. Motion is subtle. Nothing moves if Windows' animation effects are off.

A window where nothing happens draws nothing. The graph of the statistics therefore takes a step with each reading instead of gliding, which had cost 13% of a processor core.

- Remote input waits until the new picture is drawn and the previous screen has slid out of view.
- The zoom glides, for the pointer as well, as both read the same place.
- Another screen of the Mac slides in from its side once its first picture is there. The time to connect is not lengthened, and the last picture stays in sight meanwhile.
- It does not slide where the last session has to end first: after a virtual screen, and from Smooth to Smooth.

### Windows of a session

Each Mac has a window of its own, and several Macs can be open at once. The size, place and monitor of a window are remembered for each Mac. This PC stays awake while connected.

### Bar

While connected, a bar floats on the picture with the Mac's screens, sound, view only, screenshot, statistics, always on top (on Windows), full screen, minimize, **Settings** and **Disconnect**. Each takes one click, also while **Settings** is open.

**Settings** opens a panel under the bar with every setting of the session as a plain line, like those of the start window: the picture, then the keys, then the clipboard and what types for the user. In a low window the lines come closer together, so that none has to be scrolled to at 1080 × 560. A window that is lower still, or so narrow that the tools are in the panel too, can need scrolling.

What has several choices opens a menu, downwards if there is room and never outside the window. A choice leaves the panel open, and an action on the Mac closes it. The keyboard goes into a menu only for a user who opened it by keyboard. With the mouse it stays with the Mac.

A narrow window first moves the screens into that panel, then leaves out words, and then moves the tools. It folds down to the Mac's name. Ctrl+Alt+Home brings the keyboard to the bar, and Escape back to the Mac.

#### Changing quality or screen

A session cannot change its quality or its screen, so Farpane connects again in the same window, without locking the Mac in between ([rule 10](#rule-10-do-not-harm-the-host)).

- View only stays as it is during such a change, also if it is switched meanwhile. Going back to control needs no new connection unless the session was opened only to watch.
- While view only is on, disconnecting does not lock the Mac, and the button's tip says so.
- Leaving during such a change, with the lock on, first finishes connecting, as only a session can lock the Mac. The window says so, and leaving once more closes it at once without the lock. After a virtual screen it waits 5 seconds first, for macOS to bring the monitors back.

The delay that the window shows is the network's round trip as Windows measures it on the TCP connection. It does not include encoding, decoding or drawing.

#### Statistics and screenshots

The statistics lie over the picture. They show the delay with a graph, the pictures and the data, the size, the time connected, and for video its kind of color (4:4:4 or 4:2:0) and the graphics card that decodes it. In Standard and Exact, the rate of the video that comes beside the sound stands on its own. A file holds the rest: decoding, drawing, waits and losses.

A screenshot of the Mac takes one click and is saved where Windows keeps its own, and nowhere else if that folder cannot be reached. It has the size that the Mac sends, which in Standard and Exact follows the window unless **Every pixel** is on.

### Full screen

The bar has a button for full screen and one to minimize, in a window as well as in full screen, and Ctrl+Alt+Enter does the same as the first. Full screen has no borders and no taskbar. There the bar shows for four seconds, then goes up. It comes back when the pointer rests at the middle of the upper edge, so the Mac's menus beside it stay within reach. Ctrl+Alt+Enter also leaves full screen.

#### Always on top

A button keeps the Mac's window above all others, remembered for each Mac. It moves into the panel with the other tools where the bar is narrow. While another window of Farpane is in use, such as the start window with its settings or a dialog for a file, the Mac's window steps down, so that it covers none of them. Farpane's message boxes are on top themselves. Linux has no such button ([section 7](#what-differs-from-windows)).

Overlays of RivaTuner Statistics Server, which comes with MSI Afterburner, do not show in Farpane, on purpose ([ARCHITECTURE.md](ARCHITECTURE.md)).

### Files

Files and folders that are dragged over the picture are dragged on the Mac too, so its folders open and light up as usual, and they land in the folder where they are dropped. This works in every mode. The Mac says into which folder they were dropped. There is no setting for it, but the Mac has to offer the function, as macOS 27.3 does, and the folder must allow it.

- Files dragged on the Mac can be taken to Downloads: a target below the bar takes them, and so does letting them go outside the window.
- Files of this PC have to be let go on the picture itself. In the margin beside it, or on the bar or a menu, nothing is copied.
- A line at the lower left says how each copy goes, with its progress in percent, and can cancel it. It offers **Show in folder**.
- A file with the same name is never overwritten, on either side.
- Farpane removes unfinished files on this PC. If another program blocks removal, a warning names the folder to check in Downloads. On the Mac an unfinished file stays, as Farpane cannot remove it there.
- Links are left out, also one that is dropped itself, and so are the parts of a Mac's file that Windows has no place for.

Before Farpane disconnects, closes the window, or changes the quality or the screen while files are copied or waiting, it asks. **Keep copying** is the default for Enter and Escape. The copies are stopped before the requested action is carried out. If they end while the question is open, the question goes away and nothing else happens, as the user did not say that it should. A lost connection, view only, and closing while another session is on its way ask nothing. No update or quit can reach a window that is copying, as Farpane does not end or update while a Mac is open.

The rules that protect both computers are in [rule 7](#rule-7-view-only-clipboard-and-files).

### Shortcuts

**Ctrl+Alt+Enter** toggles full screen, **Ctrl+Alt+Home** brings the keyboard to the bar, and **Ctrl+Alt+I** shows the statistics. They always stay local, and cannot be changed yet.

Windows' own keys (the Windows key and Alt+Tab) go to the Mac never, in full screen (the default), or always, after [Microsoft's shortcut routing model](https://learn.microsoft.com/en-us/windows/win32/termserv/terminal-services-shortcut-keys). Ctrl+Alt+Delete and Win+L always stay with Windows, and Alt+F4 always closes the window. **Press on the Mac** has Command+Tab, Command+Space, Mission Control, Force Quit and Lock Screen.

Windows' own keys go to the Mac only while it takes input: not in view only, without control, while the Mac is silent, or while there is no session or another one takes its place. Windows sees such a key go down and up, or neither, also when that changes while the key is held. A key that is held across such a change, or Tab once Alt was let go, does nothing more on the Mac until it is pressed anew. [Section 7](#what-differs-from-windows) says how Linux differs.

### Keys

The default layout is friendly to Windows users: Ctrl+C, X, V, A, Z, Y, F and S act as their Mac equivalents, with Ctrl+Y as Command+Shift+Z. A Mac-like layout maps Ctrl to Control. In both, Alt is Option and the Windows key, where it can be captured, is Command. One switch sends Ctrl as Ctrl, for terminals where Ctrl+C must interrupt. Farpane never guesses which app is in the foreground on the Mac.

### Typing

Normal typing uses composed characters, and shortcuts use key identity. AltGr, dead keys, repeats and input method commits are each handled once. Escape, F1 to F20 and other keyboard layouts work. If a character, such as an emoji, cannot be typed, Farpane says so. It never silently overwrites the clipboard.

#### Right after connecting

A Mac ignores keys and clicks for about 2 seconds after it has accepted the password, counted from the sign-in and not from the first input ([TESTING.md](TESTING.md)). The session therefore keeps input back for 2.5 s after signing in and then sends it in order. What the user copies on this PC meanwhile keeps its place in that order, so that each paste gets the copy that was made before it. A line says so once the user has typed or clicked.

- What waits is dropped when the user disconnects, only watches, or the Mac falls silent.
- If the desktop gets another size meanwhile, clicks are dropped too, with what was typed beside them, but not what was copied. What is left then waits until the new size is there.
- Files cannot be dragged to the Mac until then.

### Pointer and scrolling

Farpane forwards precise pointer motion, the left, right and middle buttons, double-clicks at Windows' own speed, drags, and horizontal and vertical scrolling. Windows precision touchpad scrolling is forwarded smoothly, and a touchpad pinch becomes the Mac's own zoom gesture. Scrolling can run at a quarter to three times the speed and can be reversed; the wheel and the touchpad each have their own setting.

The Mac's pointer shape is drawn with its hotspot in every mode, on Windows, and duplicate cursors are hidden. All held inputs are released on focus loss, capture exit, a change to view only and an orderly disconnect. Local state is cleared when the transport is lost.

### Clipboard

Text goes both ways, each way with its own switch, off by default. All languages, emoji and several lines work. Pictures, such as screenshots, have a switch of their own, also off by default. **Type the clipboard** types the text as keys. [Rule 7](#rule-7-view-only-clipboard-and-files) has the full rules.

### Disconnecting

**Disconnect** closes the viewer. By default it does not request a logout, sleep or lock on the Mac, and Farpane explains that the Mac may remain unlocked. A setting for each Mac, **Lock when disconnecting**, is off by default and sends Control+Command+Q. Right after signing in the Mac would ignore that too, so it is sent once the Mac listens. If the Mac did not confirm that it got the keys, Farpane says that it may not be locked, also after the last window was closed or when no window can open. Nothing tells whether the Mac is locked.

### Typing the saved password

This is for the Mac's login window and lock screen, and is under **Type on the Mac**. The reference Mac does not report that it is locked, so Farpane asks each time before it types. It never runs by itself, never adds Return, and is unavailable when sharing another person's console. A password with a Tab, a line break or a character that the Mac cannot take is refused as a whole.

Typing stops at a click on the picture, at any key or shortcut of the user (also one from **Press on the Mac** or one of Windows' own keys), when the Mac falls silent, when the focus is lost, and at a change of session. Farpane says if only part was typed. The same applies to typing the clipboard, which also counts every kind of line break before it asks.

## 4. Modes, picture and sound

### Why there are several modes

A Mac can send its screen in different ways, and none of them does everything. A high frame rate does not establish pixel accuracy, and a lossless picture does not guarantee video with low latency. The mode is therefore chosen by workload and capability, and **Auto** chooses one so that most users never have to. Sound works in all of them.

| Mode | What it is for | How it works | Network, with a video playing | Limits |
|---|---|---|---|---|
| Auto | The default. Smooth wherever that works, and Standard elsewhere | Picks one of the two | As the mode it picks | Never picks Exact |
| Smooth | Everyday work, video and movement | Apple's media negotiation (Apple calls it High Performance), protected real-time video and audio over UDP, HEVC, feedback, dynamic sizing and stereo playback | About 54 Mbit/s, or less with a limit | Shows only the main monitor or a virtual screen. One viewer at a time for each Mac. Fine details can be a little soft |
| Standard | Wherever Smooth cannot run, and the Mac's other monitors | Apple's adaptive DCT updates over TCP, with ordered picture and cursor updates | About 74 Mbit/s | Fewer pictures a second while a lot moves |
| Exact | Checking colors, small text and single pixels | A standard connection with lossless RFB rectangles over TCP (Apple calls it Full Quality) | About 274 Mbit/s | Needs a fast network |

The network figures were measured on the reference Mac at 3840 × 2160 on 26 December 2026; a still screen takes far less in every mode ([TESTING.md](TESTING.md)). Smooth showed nearly 60 pictures a second at that size.

Smooth is the best choice most of the time, so Farpane starts with it. Standard and Exact stay because Smooth has limits that Farpane cannot change:

- **UDP.** Smooth sends video and sound over UDP ports 5900 to 5902. Many VPNs, company networks and SSH tunnels carry only TCP. Standard and Exact use one TCP connection.
- **One viewer.** If another computer already uses Smooth with a Mac, the Mac refuses a second one. Standard still connects.
- **One monitor.** Smooth shows the main monitor or a virtual screen. Standard and Exact show any monitor.
- **Detail.** Smooth is video, so the picture is very close to the Mac's screen but not the same. Only Exact shows every pixel as it is.
- **A newer Mac.** Apple asks for a Mac with Apple silicon and macOS 14 or later.
- **Decoding.** This PC needs a graphics card or a fast processor that decodes HEVC video. Standard needs neither.

Standard and Exact both use the older way. Standard lets the Mac compress its picture and send less while something moves. Exact has it send every pixel unchanged, which took almost four times as much of the network ([TESTING.md](TESTING.md)). Exact is also what the other modes are compared with.

### Acceptance conditions

| Mode | Condition |
|---|---|
| Exact | Offer Raw and Zlib, and no lossy encoding or media. At 1:1 every decoded source pixel maps to one device pixel. The RGB values match deterministic lossless fixtures exactly before display color management. No chroma reduction or sharpening |
| Standard | Text is stable after motion, damage and scroll updates are correct, and no stale tiles remain after a resize. |
| Smooth | Verify the actual negotiated codec, resolution, chroma, range, cadence, color and audio sync. Advertise 4:4:4 or 60 pictures a second only on tested combinations. Never label this mode lossless |

In Standard and Exact, only the changed parts of the picture are sent and drawn.

Every mode is always encrypted. Standard and Exact use the same encrypted records (Gate A), and Smooth uses protected media. A mode in which encryption cannot start is not offered.

### Exact updates

The Mac sends the first lossless encoding that it recognizes in the list, which is Zlib. All Zlib rectangles share one compression stream for the whole connection, so none can be skipped.

Farpane asks the Mac to push changes and asks again after every display layout. The Mac does not read input while it is sending an update, so Farpane reads the socket continuously and never makes it wait for painting. While minimized, pushes are paused. On return, they are resumed and one full update is requested.

Pushes are also paused for a slow decoder, and resumed with one full update, as after minimizing. They are paused only when updates have waited more than 100 ms behind the one being decoded for at least 250 ms, and until that wait is below 30 ms. What waits behind a requested full update is not counted until all of it is decoded, which can take several messages; otherwise the full update after each pause would cause the next pause. The age of the update being decoded is not used, because on that basis the Mac was paused about once per update with little or nothing waiting.

On a fast network there was no meaningful difference between pushes and requesting each update, so the choice of pushes stays open until a slow network and a decoder that really falls behind have been tested. With a full-screen scrolling page at 6016 × 3384, Exact reached about 6 updates a second ([TESTING.md](TESTING.md)). Farpane tells users that Exact favors exactness over smooth motion.

### Smooth limits

[Apple's published requirements between two Macs](https://support.apple.com/en-ie/guide/mac-help/mchl1883115d/27/mac/27) name UDP ports 5900 to 5902, a 75 Mbps network for a single 4K display, and a virtual screen of at most 3840 × 2160.

The Mac names its media ports, and it sends to the same port numbers on this PC. Windows may ask whether to allow Farpane when it opens them. Smooth works whatever the answer, without admin rights and without a firewall rule, and Farpane does not explain the question beforehand (Gate F).

Farpane asks for one picture per frame up to 8,912,896 pixels, the most that comes as one picture, and for four strips above that. With strips:

- A session counts as open once every strip has shown its first picture, as the rest is black until then and nobody should click there.
- If some strips are missing for a second, Farpane asks for a new keyframe, and after ten seconds it gives up and says so.
- The same applies to a session whose desktop gets another size: what is held is let go, the old picture stays, and input is dropped until all of the new one is there.
- Later pictures are shown strip by strip.

If the video does not come or does not fit, the session ends and names Standard. No real monitor above 3840 × 2160 has been tried ([TESTING.md](TESTING.md)).

### Lost packets

A lost packet must never freeze the picture permanently. Farpane waits briefly for reordered packets and does not rely on resent ones. After a loss it holds the last good picture until the Mac's repair arrives, and it does not decode on with a picture simply missing. [ARCHITECTURE.md](ARCHITECTURE.md) has the timing of the requests.

Showing readable motion from stand-in pictures while a repair is on its way would also show some wrong text, so it is not built.

During a Smooth session, Farpane offers Standard when loss stays at 1% or more for two consecutive 5-second windows, or when losses keep the picture frozen for most of 10 s. It does not wait for a higher loss, as the picture froze at 1% in testing, and it does not go by the rate, as healthy H.264 was measured at 13.5 Mbit/s ([TESTING.md](TESTING.md)). On a network that keeps losing packets, restarting the media does not help.

### Slow networks

The bitrate limit that Farpane offers is the ceiling of what the Mac sends. It is 60 Mbit/s without a limit, as the Mac sends no more. The user can lower it for each Mac to 30 or 10 Mbit/s. A change during a session holds for that session, as with the quality. A new offer on the same ports changes the limit during a session, with a pause of 0.25 to 0.35 seconds. The statistics show the limit beside the rate.

By itself the Mac slows down to about 20 Mbit/s and no further, and on a slower link the picture froze for seconds at a time. Farpane therefore slows the Mac down:

- When packets queue for more than 200 ms, or 5% get lost, for two seconds near that rate, Farpane makes an offer below what arrives, but not below 3 Mbit/s.
- After 15 calm seconds it tries half as much again, and it waits twice as long each time that turned out to be too much.
- Each report tells the Mac the longest run of packets lost since the last one.

Farpane does not ask for fewer pictures or pixels, as even 8 Mbit/s carried full movement. The slow links were emulated; no real slow network has been tried ([TESTING.md](TESTING.md)).

### Auto

New Macs start with Auto.

1. For one of the Mac's other monitors, Auto uses Standard, as Smooth cannot show it.
2. For a virtual screen and for the Mac's main monitor, with or without sound, it takes Smooth.
3. It takes Standard if this PC cannot decode that or Smooth does not start, and says why. With a virtual screen it asks first, because Standard would show the Mac's own monitors to anyone near the Mac.

Auto never picks Exact, as that would fill a slow network without asking.

A forced mode fails with a reason and a specific alternative. If the user selected lossless, a lossy mode must never be selected automatically. A mode that the user picks ends Auto, wherever they pick it: in a menu, with **Use Standard** on a bad network, or with `--picture`. A change that fails brings Auto back with the rest. **Use Standard** says that the Mac's own screen turns on if there is a virtual screen. `--screen` needs Smooth, so it is refused together with another `--picture`.

### Fallback

Farpane tries the best option first. Whenever something fails, it says why and offers the next best option by name, so that the user is never left at a dead end. It moves there automatically only if protection, accuracy and login context stay the same, and otherwise asks first. It never changes the login context, blanks a physical display or reduces protection without consent. The negotiated mode and the reason for a fallback are displayed. Each candidate gets one attempt per connection cycle.

### Monitors

Smooth shows one of the Mac's own monitors by default, without a virtual screen, so that nothing on the Mac changes. The Mac sends its sound then and goes on playing it too, while with a virtual screen the Mac's own speakers are silent.

Smooth always sends the main monitor: asked for the second one, the reference Mac sent the main one all the same. Farpane therefore uses Standard for the others.

In a session the user can find the Mac's monitors, give them names, choose one and switch without disconnecting. A change of size or arrangement on the Mac is followed. A Mac with its lid closed can still list its built-in display, so the main monitor is asked for by name, and the window opens once the Mac confirms it, or after 3 seconds.

### Virtual screens

A virtual screen is a screen of its own on the Mac, and the Mac's own monitors are off meanwhile. It can follow the window's size, but only when the user explicitly selects that and it is supported. Farpane warns that it blanks the Mac's display and silences its speakers, even when Farpane is muted. It also warns that call recorders on the Mac may take the session for a call and start recording, as one did during testing.

#### Effect on real monitors

A virtual screen can change the real ones. macOS takes them out of its arrangement for the session. Afterwards it turns on every display that it knows and applies what it once saved for that combination, so the resolution or arrangement can differ from before ([TESTING.md](TESTING.md)). No message that sets a real monitor's resolution is known. Farpane therefore warns before, signs in before and after to compare the monitors, and tells the user what changed.

#### Scaling

Macs create virtual screens correctly only at 1x or 2x; fractional requests give zoomed text. Sizes up to 2560 × 1440 points are made at 2x and larger ones at 1x. A screen that follows the window gets one point for each pixel of the window as Windows scales it, so text is about as large as in other windows. There is no choice between more space and larger text.

### Size of the picture

By default Farpane shows the existing remote display, scaled locally so that the whole Mac fits the window, keeps its shape and follows the window's size. **Actual size** uses physical pixels, with panning when the picture is clipped. The user can also choose fit width, fit height, 50, 75, 100, 125, 150 or 200%, and can turn on zooming with Ctrl and the wheel. The zoom is remembered for each Mac. Text stays sharp with Windows' scaling and with Retina screens. On a Mac with several displays, Farpane opens the main one and lets the user pick another.

In Standard and Exact, Farpane has the Mac shrink its picture to the window, because sending every pixel of a 5K display is slow. Pointer positions stay those of the full size. `--full-size` turns this off.

A resize is debounced by 250 ms, with one outstanding request. The returned geometry is verified, and local scaling is kept if the Mac refuses. Pointer coordinates are recomputed from the same transform that paints the picture, including DPI, letterbox offsets, zoom, pan and display origin. Clicks outside the image are ignored. Input is disabled during geometry changes until a matching picture arrives.

### Color

Chroma, range, matrix, primaries and transfer function are preserved through decoding and presentation. Smooth is expected to carry Display P3 primaries with the sRGB transfer function, which Farpane converts for the Windows display. SDR is requested until the whole HDR path is validated.

The Mac sends Smooth's video as HEVC in 4:4:4 by default. It can also send 4:2:0 (Main profile, 8 bits, full range), which far more graphics cards decode, but small colored text then loses sharpness. Farpane asks for 4:2:0 only if a card here decodes it and none decodes 4:4:4. It finds that out by decoding a small sample of each, and the statistics then say "less color".

### Decoding

Farpane decodes Smooth's video and sound with FFmpeg, as Windows' own decoders do not cover what the Mac sends ([ARCHITECTURE.md](ARCHITECTURE.md)). It tries NVIDIA's decoder, Intel's Quick Sync, Windows' own Direct3D 11 decoder and then software. Where more than one path could be checked pixel for pixel against software, all gave identical pictures ([TESTING.md](TESTING.md)). Direct3D 11 is meant for AMD cards and takes one if it is there, but no AMD card has been tried. It takes only 4:2:0.

Pictures are copied from the card to memory and back before drawing. Keeping them on the card would save about 2 ms each, and only where NVIDIA both decodes and draws, so it is not built.

#### Choosing the decoder

The gear in the start window's title bar offers **Automatic**, each graphics card here that decoded a small sample, and **Software**.

- The choice belongs to this PC, not to a Mac, and counts from the next connection, also in a window that is already open. A session keeps the decoder it has.
- **Automatic** takes the first decoder in the order above that decodes 4:4:4, and otherwise the first for 4:2:0. It does not time them. Where there is an NVIDIA card it stays with NVIDIA, which had the most room to spare.
- Direct3D 11 is offered for an AMD card, or if nothing but software is left, and an earlier choice of it counts only then.
- If the chosen decoder fails, the others follow, with software last. One that returns fewer or more pictures than went in has failed too.
- After a failure in a session, Farpane finds out again what decodes here before the next one.
- The decoder that follows starts with a keyframe that brings all its settings, and Farpane asks the Mac for one at once, because a still screen sends no picture that would show the need.
- The statistics name the decoder in use.

### Display refresh on Windows

Windows always composes the picture. Drawn straight to the screen, NVIDIA's G-Sync took it for a game, and on a 240 Hz monitor the refresh jumped between 4 and 24 ms and flickered. Composed, the monitor stays at 4.2 ms with G-Sync inactive. The cost is probably up to one refresh of extra delay on every display, with or without variable refresh: about 4 ms at 240 Hz and 17 ms at 60 Hz. That is an estimate and has not been measured. A driver profile would also work, but needs administrator rights.

### One session after another

The Mac's Screen Sharing service quits about 0.2 seconds after its last session. Whoever connects just then is cut off before the sign-in, and for about 8 seconds after that the Mac hangs up on everyone. This happened in some changes without a pause and never after half a second or more ([TESTING.md](TESTING.md)).

- Farpane leaves a Mac alone for 1 second after each session.
- If the Mac still hangs up before the password proof has gone out, Farpane goes on trying for 12 seconds, which cannot count as a wrong password.
- It never repeats a refused sign-in by itself.

When a session is closed, what the Mac had sent but was not yet decoded is thrown away. Closing waits up to 0.3 seconds for the Mac to read the last messages, or up to 3 seconds if they lock it. A Mac that is sending a whole picture reads nothing meanwhile. If it does not confirm in time, or the session had already ended, the start window says that the Mac may not be locked.

### Sound

#### Where it comes from

The Mac sends its sound only together with Smooth's video, and the sound comes with a virtual screen and with the Mac's own monitor alike. It is on from the start in every mode, and the speaker button mutes it.

Beside Standard and Exact, a second connection in Smooth brings the sound. That connection:

- only watches, asks nobody and never locks the Mac;
- asks the Mac to keep its video, which nobody sees, to 1 Mbit/s;
- opens once the session has opened, and ends before a session that may be in Smooth opens, as the Mac gives Smooth to one viewer only;
- is tried again like a session if it is lost.

The Mac has a least quality that it does not go below. While much of a large screen moves, the unseen video still costs 10 to 35 Mbit/s, so on a slow network the user should use Smooth or mute the sound. While the screen hardly changes it costs next to nothing.

This second connection needs what Smooth needs: it uses UDP, it takes the Mac's one place for a viewer in Smooth, and this PC decodes its video although nobody sees it. Standard and Exact alone need none of these, so muting the sound is the remedy if one of them is a problem. Muting closes the connection. The sound starts about a second after the picture in Standard and Exact. The Mac's own speakers go on playing, except with a virtual screen, so the user can mute the Mac and still hear everything on this PC.

#### Playback

Sound is AAC-ELD at 48 kHz stereo. Farpane keeps a reserve of 60 to 240 ms, as the network needs, fades around gaps, fills in lost units and corrects drift against the media timestamps. A session plays nothing until a window takes it, and follows the speaker button from then on. Sound of an unknown type is not decoded. A UDP port that stops is opened again, and reports to the Mac go on.

#### When there is no sound

A failure of the sound leaves the picture usable, with a visible reason. If the Mac gives Smooth to someone else, or no UDP comes through, the window says once that there is no sound.

- Sound that is wanted and does not come within 10 seconds is reported as missing, counted anew from each try and from turning it on. A new limit or size brings new streams and does not start the count over. Silence that the Mac sends counts as sound.
- The speaker button shows missing sound in another color and still turns it off and on. **Try again** is on the message, and makes a new player without asking the Mac for its video again.
- If the sound comes back by itself, the button shows that, unless it was muted.

The statistics log records the sound's level, reserve, gaps and losses, from whichever connection plays it, and the unseen video in a column of its own. The statistics over the picture show the rate of that video too, on its own beneath the picture's, and nothing of it in Smooth, where there is none.

#### Saved Macs with sound turned off

A version of Farpane without this rule could turn the sound off by mistake, so the first start of a version with it turns it on for every saved Mac, and notes that in the settings. The start window says so before anything plays. Until the user closes that message, connects or sets the sound, no shortcut connects by itself, and the next start says it again. The chosen quality stays.

### Further reading

- [Use high performance screen sharing](https://support.apple.com/guide/remote-desktop/use-high-performance-screen-sharing-apdf8e09f5a9/mac), Apple Remote Desktop User Guide
- [Screen sharing type options on Mac](https://support.apple.com/guide/mac-help/screen-sharing-type-options-on-mac-mchl1883115d/mac), Mac User Guide

## 5. Session and trust rules

These rules hold in every mode. A session passes through the following states:

```text
Idle → Resolving → Connecting → Negotiating → Authenticating
     → Securing → Choosing desktop (if offered) → Starting display → Active
Active → Reconfiguring → Active        (resize, display change, media restart)
Active → Remote display asleep → Active
Active → Interrupted → Retrying → Connecting
Any state → Closing → Closed
```

### Rule 1. Connection attempts

Each connection attempt has a generation ID. Cancel stops network and media work and invalidates pending callbacks. Events from prior attempts are ignored. Queued input and clipboard contents must never be replayed on reconnect. What a session keeps back until the Mac listens, both input and copies, is no replay: it was meant for the picture of that same session, and ends with it.

### Rule 2. Account sign-in requires SRP

Sign-in uses type 36, or type 33 kind 2, and the Mac has to offer type 36 in both cases. SRP does not reveal the password, and the Mac must prove that it knows the account's verifier. Only known SRP groups are accepted. The Mac's proof is checked before anything else is sent. There is no legacy VNC password fallback. Farpane relies on maintained cryptographic implementations, and interoperability is tested with synthetic accounts.

- **Fail closed.** The list of sign-in types arrives unprotected, so an impostor can leave SRP out. The attempt ends if SRP is missing, the proof is wrong or encryption does not start. Farpane must never retry with type 30, plain type 33 or cleartext.
- The same rule applies to accounts that a directory backs. If a Mac cannot complete SRP, Farpane reports the limitation and stops.
- An attended session without account credentials ([N5](#n5-asking-for-permission-without-credentials)) is not built. It must never be an automatic retry.

If SRP fails on another macOS release, the interoperability is investigated with an authorized test account. If the Mac cannot provide SRP and encryption, account sign-in is marked as unsupported on that configuration.

### Rule 3. Saved credentials

Saved credentials are bound to the settings folder, profile, endpoint, account and sign-in method. A saved Mac has one address, and its password is used nowhere else. [N4](#n4-one-address-for-each-mac) says why, and what it would take before credentials are shared between addresses. A public fingerprint by itself cannot prove which Mac answered. Farpane stops on a changed or missing expected identity. Gate G documents a local fingerprint check on one Mac.

The names and the content of saved passwords must not change from one version to the next, or every user has to type them again.

### Rule 4. Encryption and machine identity are separate checks

Every session must start encryption, so no sign in the window says so. The label **Verified Mac** is reserved for evidence about the computer itself, which Farpane does not have (N4). Gate A passed on macOS 27.3, and the test must be repeated on each supported macOS release before Farpane relies on it.

- Farpane does not offer unencrypted sessions, in no mode and on no network.
- A private IP address, a VPN or a discovery result grants no trust.
- The clipboard stays disabled until the user explicitly enables it.
- Farpane says "encrypted", not "tamper-proof". Apple's TCP records carry an unkeyed SHA-1 checksum rather than a keyed authentication code.

### Rule 5. Another user at the Mac

If another user is logged in, Farpane asks that person and offers **Cancel**. It respects a refusal. Logging in separately is not built. Farpane must never choose a separate login automatically, or switch to sharing another person's desktop.

- The Mac offers these choices only to a client that sets flag `0x40` in its first message after sign-in. Without it, the Mac was reported to share the active user's screen at once. Farpane therefore sets the flag in every mode (Gate C, passed on macOS 27.3). On a macOS release where that gate has not passed, Farpane should also warn before connecting that the session may show whoever is logged in.
- The Mac lists what it offers: ask the person, share without asking, or log in separately. When it offers to ask, Farpane uses that for sharing. Only a clear yes may start the session. After a refusal the Mac waits for another request on the same connection, so Farpane tells the user and never asks again by itself. The Mac sets no time limit, so Farpane shows that it is waiting and offers **Cancel**.
- The request window at the Mac shows only the name that the viewer sends, so Farpane sends this PC's name and "Farpane".
- A connection that the Mac closes in order can mean a logout. That session ends, and reconnecting is manual.

### Rule 6. Reconnecting after a failure

For a confirmed transient network failure, Farpane freezes and dims the last picture, suppresses input and shows the retry countdown with **Retry now** and **Cancel**.

- It retries after 1, 2, 4, 8 and 15 seconds, then stops.
- A try is used up even if it opens a connection, and all five are there again once a connection has worked for a minute. A Mac that opens and fails each time is therefore not tried forever.
- It stops at once on rejection, a trust change, a deliberate close, an ambiguous logout, a session ended at the Mac, or a decision of the user.
- Retained pictures are cleared when the session is closed or locked.

A port that is closed and a name that cannot be looked up count as transient too, as both happen while a Mac or the network comes back. A refused sign-in never does. A video that stops after it ran counts as transient, while one that never began does not. Sound that stops is told once, and the picture goes on.

### Rule 7. View only, clipboard and files

#### View only

View only is enforced in the session layer, because the Mac still accepts input from a viewer that asked only to observe. Farpane releases held keys first, then blocks input, paste, clipboard sync, file operations and commands that change the display. Local zoom and mute are permitted.

#### What the clipboard shares

Clipboard transfer requires a focused, active session and an allowed direction. Echoes are suppressed, and background sessions are never synchronized with each other. Text and pictures only are shared, each way on its own, and pictures only with a switch of their own, which is off by default, so that nobody who shares text shares pictures without having asked for it.

An answer to a request that was made with focus still counts after the focus is lost, for text and for pictures: whoever copies on the Mac and goes on in another window here wants it. In the same way, a copy that was handed over with the focus right after connecting still goes to the Mac once it listens.

#### Two rules for everything that takes a while

1. What belongs together keeps its order, also when one part of it has to wait.
2. What is still on its way, in either direction, must still be allowed when it takes effect. If the user stops sharing that way, stops sharing pictures or only watches, or another session takes over, it is thrown away, also if it is allowed again a moment later.

#### Text

Text that came from a Mac is marked on this PC's clipboard, so that no Farpane window sends it on by itself. A copy by the user is sent, even of the same text.

A copy that was made in view only is never sent, also not once control is back. The same goes for one made while there was no session, while another session was to take its place (also if that failed), or while the Mac was silent. What is still being read, or still waits for the Mac to listen, when view only, the session or the permission changes is thrown away. A picture from the Mac that is then still being made ready for this PC's clipboard is thrown away too. The Mac's text never replaces a copy made on this PC since the Mac's clipboard changed.

#### Pasting

A shortcut that pastes on the Mac waits while what it is to paste is still being read, so that the copy arrives first. What the user does meanwhile waits behind it, in order.

- If that takes more than one second, nothing is pasted, what waited is dropped, so that no Return follows without its text, and Farpane says so.
- The same happens when the clipboard changes before the read is done, as the paste was meant for the copy from before. Pressing the shortcut again pastes the new copy; still holding it does not. The line only says that the earlier paste was cancelled, as a second shortcut may already have pasted the new copy.
- It also happens when another program holds the clipboard, and when the copy is too large, its picture cannot be read or it is marked as secret, whether that was found out with the shortcut or before it, as the Mac would paste what it had before.
- A copy that cannot go is told of once. Pressing the shortcut again pastes what the Mac has, which the line says, as many people press again when nothing happens. So does the first press after Ctrl+C or Ctrl+X on the Mac, or after the Mac's own copy has come here.
- A copy made from the Mac's menus cannot be seen, so the first paste after it can be held up once without need. A paste from the Mac's own menus cannot be seen either, so it does not wait.
- Nothing waits when there is nothing new to send, when text is not shared to the Mac, or in view only. Losing the focus or the session drops what waits.

On Linux, GPUI does not tell a copy that could not be read from an empty clipboard, so there such a paste still goes.

#### Pictures

A picture goes only from a copy without text, on either side, and follows every rule for text: the focus, view only, the echo, what was copied before it was allowed, and a copy marked as secret, wherever in the archive the mark is. A picture is at most 32 MiB packed, as the file it is, and 40 million pixels, checked before anything is unpacked. The Mac gets a PNG and gives a PNG or a TIFF. Windows gives its PNG, or else its bitmap, and gets both. Converting is never done on the window's thread. On Linux a picture goes to the Mac only, as GPUI puts none on the clipboard, and on X11 GPUI gives the picture of a copy that has text too, so there the picture counts. That a real Mac takes a PNG from a viewer has not been tried.

#### Secret copies

A copy that the Mac marks as secret is thrown away as it arrives and never reaches this PC's clipboard, on Windows and on Linux. The Mac sends it all the same, encrypted like everything else.

The mark is the format `org.nspasteboard.ConcealedType`, which password managers add, in any item of the copy. Farpane looks through the whole archive before it uses any of it, so the mark counts also behind the text and past the formats that are listed for diagnostics. This PC's clipboard is left as it was, and the panel says that the copy was left out, without a word of what it held. A password without the mark cannot be told from other text. [TESTING.md](TESTING.md) has what a real Mac has been seen to send.

In the other direction, a copy on Windows that says it is secret is not sent. The panel says so, and the first paste of it pastes nothing and points to **Type on the Mac**. On Linux, GPUI does not tell of such a mark, so a copied password is sent like any other text once sharing to the Mac is on. The choices that turn it on say so there. **Type the clipboard** needs no sharing and sends only what the user asks for.

#### The clipboard archive

The Mac sends its whole clipboard in one archive, so short text can arrive with megabytes of images. Farpane decompresses it as a stream, keeps only the text, or one picture while there is no text, and discards the rest. The limit of 1 MiB applies to the extracted text, and 32 MiB to the picture. Skipping an item that is too large must not end the session.

#### View only and virtual screens

In view only, the size of the window is remembered, and the Mac's virtual screen gets it once control is back. The same goes for a session that the Mac let only watch, whatever the user chose. The size chosen for a virtual screen before connecting is always asked for once, as the session needs one.

#### Files

- Files are copied only when the user drops them, never by themselves. Only a session that controls the Mac copies. View only stops a copy that runs, and so does the end of its session. A folder that the Mac names without a drop from here does nothing.
- The Mac's names for files are not trusted. They are turned into names that Windows accepts, they cannot leave the folder, and they never replace a file. A copy is unfinished in a folder of its own until all of it is there. No name and no path of a file goes to the log.
- Farpane uses only paths that were announced while the left button was held and moved. It ends the Mac's drag with Escape before releasing the button. The Mac reuses the same number for all drags. If an earlier gesture has no matching end, the user must check the offered paths and choose **Copy to Downloads** or **Cancel**. A drag that is not of files, such as a text selection, may also require confirmation on later drops in that session.
- A copy to this PC is reported as stopped only by the thread that writes it, once nothing more can come and what was unfinished is gone. If the last file was already in its place, the copy is reported as done.
- A download ends after two minutes without a reply for that file. An unreadable reply ends the affected upload or download at once. Other copies continue. A file with more or fewer bytes than the Mac announced is not kept, nor one with a message that cannot be read. Links are not followed, not even one that was dropped itself.
- At most four files or folders are copied at once in a session, both ways together, and the others wait for their turn. With 143 at once the Mac's own `SSFileCopySender` crashed, which ended the session (macOS 27.3).

### Rule 8. Settings, passwords and files on disk

#### Saving settings

Settings are versioned, and each save replaces the file as a whole. If that fails, the old file stays as it was and Farpane keeps what changed. It says why and offers **Try again**. The next change tries too, and so does closing a window, but nothing tries by itself, except during the minute before Farpane ends when nothing can ask the user.

The last window does not close over something that is not saved: it asks whether to try again or to close without saving. If the start window was closed before, it opens for that question, and a message box asks it if no start window can open. Only settings that are left alone, because a newer Farpane wrote them or they could not be read, are not asked about, as the user was told at the start that no change is saved.

Settings that cannot be read or copied are never written over, and passwords are then left alone too. Settings of a later version are left alone. A late look at the monitors needs the same address and user as before.

The settings never hold a password. Credentials, key events, clipboard content, picture data and tokens must never be logged.

#### Passwords

Passwords are in Windows Credential Manager. If it is not available, Farpane says so and the user types the password each time. **Remember the password** can still be turned on then, although it does nothing.

Passwords are not in the settings file, so either place can fail alone, or Farpane can end between the two writes. Farpane therefore keeps an order that is safe to break off after any step:

- **Keeping one.** The Mac is saved first. If that fails, the password is not kept and the user is told, so that none stays behind without its Mac. The one exception: if a password is already kept for the same address and user, the new one takes its place all the same, as that leaves behind no more than there was. If the password cannot be kept, the next sign-in asks for it.
- **When the Mac accepts a different password**, Farpane replaces or deletes the old one. If the user has continued typing, Farpane leaves the input alone and does not save the submitted password. At submission it records only whether a typed password differs from the saved one. If the vault becomes unreadable while waiting for the Mac, a confirmed mismatch allows the old password for that same login to be retired. If neither read establishes a mismatch, Farpane leaves the unknown entry alone, and it may be offered later.
- **If removal fails**, Farpane blocks the old password for this run, tells the user and records the pending deletion as soon as it can. If neither store can be changed before exit, the next start may offer the old password again. Protected settings and their credentials remain unchanged on disk.
- **Deleting one**, because its Mac is deleted or **Remember the password** is turned off. The settings file first notes the ID of that Mac in `toForget`, and nothing more than the ID. Then the password goes, even if the file could not be written, and then the note. As long as the note is there, that password is never used, also not if passwords are to be kept again. If it cannot be deleted, the start window says so and offers **Try again**, until that password is gone or the user closes the line. What goes well for another Mac does not change that. Each start tries once more, whether or not the Mac is still in the list.
- **When only the file fails.** The password is gone and nothing writes it back. The message names the Mac that is not deleted yet, and it comes back without a password if the user closes Farpane without saving.

A version of Farpane that does not know `toForget` ignores it and leaves it out when it writes the file. A password that was still to be deleted then stays in Credential Manager.

#### Logs and diagnostics

Diagnostics are local and exported only on request, with addresses and the names of people, Macs, monitors and this PC replaced. Farpane notes in its log each step of a connection, what the Mac answers, and every error. Addresses, host names and user names are written there as `<Mac 1>` or `<user 1>`, while the window shows them. Each line goes to the file at once, so that a crash inside a library, which is no panic, still leaves a last line.

For a report about the picture, the diagnostics hold:

- the versions of Farpane, Windows and FFmpeg, or why FFmpeg could not be loaded;
- the decoder that was chosen and the best one on this PC;
- from the log of the sessions, the decoder that was planned with the color it takes, the one that decodes, and why one gave way to another;
- the size of the Mac's desktop, and with the statistics open those of the picture and the window;
- whether a layer or image tiles draw, and what error ended the layer.

They do not say which graphics card draws (C8 in [BACKLOG.md](BACKLOG.md)).

#### Folders

With `--folder`, the settings, the log and the statistics are in that folder, and the passwords are in Credential Manager under the name of that folder, so that a test never touches the real ones and two folders never share any. Farpane Test, which the test installer makes, always uses a folder of its own, however it is started.

Everything of Farpane's own is below one folder. Without `--folder` that is `%LOCALAPPDATA%\Farpane`:

| What | Where | How long it is kept |
|---|---|---|
| Saved Macs and settings | `macs.json` | Until the user deletes a Mac |
| A copy of a list that was damaged | `macs.damaged.json` | Until the next damaged one replaces it |
| Log | `logs\farpane-YYYY-MM-DD.log`, one for each day by local time | The last 7 files, with those of older versions |
| Statistics, only while they are open | `stats\stats-YYYY-MM-DDThhmmssZ.csv`, in UTC | The 10 that were written last |
| Statistics of versions up to 27 December 2026 | `stats\earlier` | Until the user deletes them |

What the user asks for goes elsewhere: screenshots to Windows' folder for them, files from the Mac to Downloads, and shared Macs and diagnostics to where the user says.

#### Deleting old files

Old files are deleted at the start, on a new day and with new statistics. Only files that have exactly a name that Farpane gives are counted or deleted, never a copy or one that the user renamed. The log of today and statistics that are being written always stay. A log that cannot be deleted takes the place of a newer one, so that there are never more than 7. Old statistics that cannot be deleted, because another program has them open, are tried again the next time instead, as they are measurements that someone may still want. For the same reason the limit does not count the statistics of older versions, which had no limit and which Farpane never deletes.

There is no limit on the size of a log. A limit checked only at the start would not bound a long session, a busy day wrote about 0.5 MB, and a second file for a day would push out older days.

#### Saved Macs in the roaming profile

Versions up to 27 December 2026 kept the saved Macs in `%APPDATA%\Farpane`, which Windows can take along to other PCs. The first start of a later version copies them, puts the whole copy in place without ever replacing a list that is there, and only then deletes the old one. If that fails, Farpane goes on with the old folder and tries again at the next start. An older version that is still open gets the command line instead, as two would undo each other's changes. Passwords do not move: their names in Credential Manager have the ID of the Mac and not the folder. An older version that is started later finds no Macs, and another PC that shares the roaming profile does not either.

#### Installer and portable zip

The installer does not install over a Farpane that runs. Uninstalling keeps the saved Macs, the log, the statistics and the passwords.

The portable zip holds the same program, FFmpeg and licenses, to unpack into any folder.

- The file `portable.txt` beside the program makes it keep its saved Macs, log and statistics in the folder `data` there. An installed Farpane has its own, and both can run at the same time. `--folder` takes precedence.
- No zip has a folder `data`, and the folder inside it has no version in its name, so a newer zip that is unpacked over an older one keeps the Macs.
- If `data` cannot be written to, Farpane says that the changes are not saved, and uses no other folder.
- The passwords stay in Credential Manager, for this user on this PC, and another PC asks for them again. Their names start with `Farpane portable` and not with the folder, as a memory stick can get another drive letter each time. A copy of the folder therefore shares them on the same PC.
- Windows also keeps the taskbar's list, with the names of Macs.
- It does not update itself, and opens the release page.

#### The copy from the Microsoft Store

It is the same program in a package (MSIX), beside which an installed Farpane can run.

- Its saved Macs, log and statistics are in `%LOCALAPPDATA%\Packages\<package family name>\LocalState`, which Windows removes with it. It never uses the usual folder, where Windows would show it the files of an installed Farpane and keep its changes elsewhere.
- Its passwords in Credential Manager start with `Farpane from the Store`. Windows does not remove them with it.
- The Store updates it. It asks no feed, and the settings say who updates it.
- It opens `farpane://` links without asking first, as a package can only declare that. If an installed Farpane has them too, Windows decides or asks which one to use. That was not tried.
- The taskbar's list starts it by the name that the package gives it, not by its path. Outside its package it would be another copy, without its Macs.

The same storage rules for Linux are in [section 7](#storage-and-passwords).

### Rule 9. Follow the Mac's status messages

Farpane follows the status messages that the Mac sends (`0x14`) and ignores unknown codes.

| Code | Meaning | Action |
|---|---|---|
| 1 | Someone at the Mac ended the session | Close with that reason. Do not reconnect |
| 2 | The clipboard changed | Fetch it if clipboard sharing is allowed |
| 4 | Heartbeat, about every 2 s when idle | Record that the Mac is alive. Never fetch the clipboard. After 8 s with no data at all, block input and show **Not responding** |
| 5, 6 | The displays went to sleep, or woke up | Show the state. Do not treat it as a network failure |
| 17 | The Mac's user session changed | End the session and let go of the picture, as whoever is there now did not agree to be watched. Do not reconnect |

Logging in at the Mac's login window through Farpane may end the session in the same way. That was not tried.

### Rule 10. Do not harm the host

Overlapping requests were reported to crash the Mac's capture service, and in one case to log the console user out.

- Only one display change or media offer may be outstanding at a time. Farpane waits for its answer and the new layout before it sends the next, also before the first change of a session, and skips sizes that are outdated by then. A change that crosses a restart announced by the Mac has not been tried.
- Before a virtual screen changes size, the update request is reduced to a single pixel. It is restored after the new layout arrives.
- One media offer is sent for each port announcement. An unanswered offer is never resent; the session ends at its deadline instead. A real Mac has named its ports twice before it answered, and one new offer after the answer is right then.
- Tests that change displays or restart media must run only on a Mac with no unsaved work.

#### Never leave the Mac without a viewer while switching

macOS locks itself when its last viewer leaves, if it was locked when that viewer came. Disconnecting for about a second at each change of quality or screen would therefore lock the Mac each time.

- The next session opens while the last one still runs, and the last one closes after that. Between the two, the user's input goes to neither.
- If the next one fails, the last one stays, and only what the change itself had set is taken back.
- The Mac allows one Smooth session and one virtual screen at a time. Between two of those, a view-only connection that asks for no pictures holds the Mac. If that connection fails, nothing is changed and the user is told why, unless someone at the Mac agreed to share it, as they are there and would only be asked once more.
- If the network loses the holding connection, it is made again up to three times, after the same kinds of failure as for any session. If someone at the Mac ended it, or the Mac refuses it, nothing connects any more: the change is given up, also one that is about to open, and only the user can try again. The same goes for the first session while the next one is opened.
- The holding connection stays until the next session has opened, also while Farpane tries again.

This was confirmed on a real Mac, which stayed unlocked through changes of quality and screen ([TESTING.md](TESTING.md)). The Mac may still lock at the final disconnect.

## 6. Finding and reaching a Mac

A user can find a Mac by name, save it once, reach it over an existing network or VPN, and understand why a connection failed. Farpane uses Apple's built-in service, with nothing to install on the Mac, no account service and no public port forwarding.

| | What | State |
|---|---|---|
| [N1](#n1-names-and-addresses) | Names and addresses | Built |
| [N2](#n2-nearby-macs-through-bonjour) | Nearby Macs through Bonjour | Built |
| [N3](#n3-checking-a-connection) | Checking a connection without signing in | Built |
| [N4](#n4-one-address-for-each-mac) | Several addresses for one Mac | Left out |
| [N5](#n5-asking-for-permission-without-credentials) | Asking for permission without an account | Not built |
| [N6](#n6-tailscale-device-picker) | Macs that an installed Tailscale knows of | Built, never tried with Tailscale |
| [N7](#n7-links-and-portable-profiles) | Links, and files with a Mac | Built. The installer's box for links was not tried |
| [N8](#n8-directory-accounts) | Directory accounts | Not tested |
| [N9](#n9-vpns-and-tailscale-as-a-network) | VPNs and Tailscale as a network | Not tested |

[TESTING.md](TESTING.md) lists what still needs real Macs, networks or people.

### Rules for all of them

**The normal path.** The path with one address stays as short as it is. Manual entry stays available if every way of finding a Mac fails.

**Common lifecycle.** Work is tagged with the profile or draft ID, the edit revision and the attempt generation. It is cancelled on an edit, a change of selection, a replacement launch or the closing of the window. A stale result must not change a field, write credentials, start a session, show an old consent prompt or update the wrong status. Queues and workers are bounded. No DNS, network, process wait or blocking file work runs on the interface thread. No unbounded thread is detached per keystroke. Deadlines can be tested with a simulated clock.

**Common privacy.** Candidates, raw DNS answers, IP addresses, peer IDs, user names, directory domains, machine and interface names, fingerprints, file paths, raw links and the output of providers stay out of logs, diagnostics exports, crash messages and taskbar labels. The local details view can show the selected endpoint. Farpane logs the stage, duration, counts, anonymous IDs and normalized failure codes. Raw errors of the system or of subprocesses are not formatted into logs. Historical lines are sanitized on export. Portable profiles are an explicit exception for the fields listed in N7.

**Never accepted:** automatic sign-in triggered by a link or by discovery, a credential used at another address, a fallback to weak authentication, unprotected guest access, unbounded background work, an action after cancellation, logged secrets, or a diagnostic claim without matching evidence. Every path that opens another socket is to be reviewed, especially a screen lookup, the holding connection and Standard's hidden sound connection.

### N1. Names and addresses

The field **Computer name or IP address** is in **Add** and **Edit**. Its help includes `studio.local`, `studio.example.test` and `192.0.2.10:5900`. Saved Macs can be searched by name and address. Entry works by keyboard alone, and the command line takes the same addresses.

**Accepted input.** A host name, IPv4, bare IPv6, bracketed IPv6, or a host with an optional decimal port from 1 through 65535. The default TCP port is 5900. IPv6 with an explicit port requires brackets. DNS search names and absolute names with a final dot are preserved. The IPv6 interface scope is kept when needed, and a scoped link-local address is not silently treated as routable on another interface.

**Rejected input.** Outer whitespace is trimmed. Empty hosts, malformed brackets, invalid ports, control characters, embedded credentials, URL paths and ambiguous input are rejected. A recognized full link is handed to the preview of N7.

**Comparing.** The entered spelling is kept for display. Parsed IP addresses are compared in binary form, and DNS names case-insensitively with their effective port. Relative and absolute DNS names stay distinct. Today's DNS answer is not used as a saved name or as a trust key.

**Resolving.** Ordinary names go to the system's resolution. On Windows, Farpane first asks the local network itself for a name such as `studio.local` ([mdns.rs](../crates/farpane-session/src/mdns.rs)), and the system only if nobody answers within a second. Windows waits for every network adapter, and with the virtual ones of Hyper-V and WSL a lookup took 15 seconds, at every connection and every change of the picture ([TESTING.md](TESTING.md)).

- Farpane keeps no address, so a Mac that got a new one is found.
- The question goes out on every adapter, and the first answer counts.
- If no address from it answers, the session also asks Windows and tries what is new there, such as an address on another network or an IPv6 one. It does not if the Mac refuses, as that is an answer and the lookup is slow.
- **Check connection** tries only the first addresses, and has no time for the second lookup.
- Linux answers at once by itself.
- A name with more parts, such as `mac.corp.local`, is left to the system.

A failed local discovery is never forwarded to an external lookup service. Farpane explains a failure of a local name without asserting that the Mac is offline.

### N2. Nearby Macs through Bonjour

Windows' own DNS-SD does the search, so it needs no new dependency and raises no question of the firewall. On Linux, Macs are found through Avahi.

1. Opening **Find Macs** starts browsing `_rfb._tcp.local.` on eligible network interfaces. There is no background address sweep, generic port scan, network-wide sign-in or account lookup.
2. The advertised service instance is resolved to its SRV host and port, then to A and AAAA records as needed. Cache expiry, removal and network changes are respected. Display labels and TXT fields are untrusted, and unknown metadata is ignored. A durable target name is preferred, and a display label is never used as a host name.
3. The records of one service are grouped, whichever interface they came on, and duplicate answers are combined. Distinct targets with the same label are kept apart, with enough context to tell them apart. Saved profiles are never merged by name, IP address, TXT data or similarity. An RFB advertisement may belong to another type of server, so it is labelled as a candidate until compatibility is established.
4. Partial results are shown promptly. After 5 seconds with no results, the window shows **No nearby Macs found** with **Refresh**, manual entry, and help for Screen Sharing, network isolation and multicast filtering. While open, it keeps accepting updates. The visible set is capped at 256, bursts are coalesced and truncation is explained. **Close** cancels the browse and releases callbacks and sockets.
5. Selecting a candidate fills an unsaved draft. It cannot trigger the automatic screen lookup of a saved Mac, write a profile, load a password or start a sign-in. Editing the proposed target discards any transient resolved addresses.

A service that is heard of again after 30 seconds or more is asked about again, so a changed name or port shows without a goodbye.

**One limit.** One name is one row, whichever interface it was seen on. Windows does not say on which interface it heard a name, so two Macs with the same name on two networks of this PC, such as Wi-Fi and a virtual network, show as one, and only the one that answers first can be chosen. The other needs its IP address. A wrong Mac does not get the password, as SRP never sends it. Searching each interface by itself would tell them apart. That was left out, as it takes more unsafe code and many more queries.

### N3. Checking a connection

**Check connection** is in the form for a new Mac, beside the address of a saved Mac in all settings, and beside the message that a Mac could not be reached. A Mac with an open session is not checked; the statistics in its window say how video and sound arrive. A check that is closed while it connects can hold up the next sign-in to that Mac by up to 5 seconds. A result is shown only until the panel closes, so it has no age.

The check tests the address of the Mac. It never signs in, looks up screens, takes the Smooth slot, changes a display or sends a permission request. The automatic look at the screens waits for a draft that is being checked. **Connect** is the explicit way to continue into authentication and media. The check shows the address, time, elapsed duration, outcome and one next step per stage. Results are cleared on edits, and addresses or generations are never mixed.

| Stage | Evidence | Meaning and next step |
|---|---|---|
| Address | Parse result | Fix the format locally. No network work on invalid input |
| Name | Resolver answers, error or timeout | A literal IP address shows **Skipped**. For failures, suggest checking the spelling, the local network or DNS |
| TCP | Connection to the effective port | Tell refused, unreachable and timeout apart. Suggest checking Sharing and routing. A timeout cannot identify a firewall |
| Screen Sharing | Read a bounded server greeting on the test connection, then close | Tell apart an unexpected service, no greeting and recognized RFB. A greeting alone cannot establish the Mac's identity or SRP |
| Identity and sign-in | Events of a real connection only | Tell apart missing SRP, invalid proof, account refusal and encryption failure. An account refusal may also mean that access was denied |
| UDP video | Negotiated ports, local socket result, accepted packets, complete picture | Tell apart a local bind failure, no media received, an incomplete picture and a decoder failure. Report a busy viewer or a refused negotiation separately |
| UDP audio | Negotiated sound, accepted audio data, decode and output events | Tell apart muted, waiting, no data, decode failure and no local sound device. Receipt cannot prove audible playback |

- Unobserved stages show **Not tested**, and disabled streams show **Not requested**. A local UDP bind, send or timeout cannot prove remote UDP connectivity or blocking. Synthetic probes are never sent to arbitrary ports. The Mac's actual negotiated ports are used, typically UDP 5900 to 5902. No duplicate sockets are opened, no firewall settings are changed and no elevation is requested.
- Standard and Exact use TCP for the picture. Sound uses a second Smooth session with its own video, and those packets are attributed to the sound connection. A successful hidden video does not prove that the primary display works. Audio and video are tested separately. The existing retry, first-complete-picture and sound deadlines are retained, and diagnostics never reset them.
- The limits of a check are 5 seconds for resolution, up to 5 seconds per TCP address and 2 seconds for the greeting, within a 15-second overall budget that leaves time for another address. Late resolver work is bounded even when the system's resolver cannot be interrupted. Test sockets are closed before a new attempt is enabled, the shutdown race of the Mac's service is respected ([One session after another](#one-session-after-another)), and a live session is not probed again.

### N4. One address for each Mac

A saved Mac has one address. To reach the same Mac at another address, the user duplicates it and changes the address of the copy. The two have their own settings and passwords. The copy of a Mac without a name has no name either, so that the first address does not show in the taskbar or in a shared file.

Several addresses for one Mac, with automatic switching between them, were built and removed again in December 2026, before any release. Farpane could recognize the account at an address but not the computer, so automatic switching could have gone to a copy of the Mac and called it the right one. Without switching, the feature saved only a second entry in the list, and for that it needed a second settings file kept in step with the first and careful handling of passwords across addresses. Most of the problems that reviews found in saving and signing in were in this feature, and those two have to stay simple.

Bringing it back would need evidence that ties the computer, and not only the account, to the encrypted connection, shown with two real Macs of which one has a copy of the other's account. Whether a kept password may be used should then be stored apart from whether the account was recognized.

### N5. Asking for permission without credentials

**State: not built.** What is published shows neither how the Mac answers such a request nor any proof of which Mac it is, so it does not meet the trust rules. Without a password that both sides know, there is nothing to check the Mac against. [TESTING.md](TESTING.md) records what the sources say and what a test on a real Mac would have to establish first. The question that Farpane puts to someone at the Mac, after a sign-in with an account, is a different function and stays as it is.

The requirements, if a test ever shows that they can be met:

1. The path is reviewed separately from account SRP. It requires a protected session, reliable consent that is bound to the request, and a documented way to verify the intended peer. The protection of input and picture is documented before real input is sent. If any requirement cannot be established, Farpane reports the limitation and the feature stays out. A guest path never relaxes the rules for account sign-in.
2. **Ask for permission** is an explicit choice. It hides the account fields, ignores any saved account, never touches the vault, and sends a single request only after **Request access**. It tells the user which name will be shown. It displays **Waiting for someone at the Mac** with **Cancel** and an initial local timeout of 90 seconds. It closes on cancellation or expiry and ignores a late yes. There is no unattended launch, background request, automatic retry or silent fallback.
3. The first scope is an attended, shared physical display in Standard, view only by default. Control requires affirmative consent and the applicable control rights. There is no separate login, virtual screen, remote lock on exit, typing of a saved password, clipboard, files, sound connection or automatic mode switching. The restrictions are enforced in the session. Evidence for Exact, Smooth, sound and other features is recorded separately before they are enabled. The session ends at once on revocation or disconnect.

### N6. Tailscale device picker

**Tailscale** is a second source under **Find Macs**. It is queried only on explicit selection or **Refresh**. There is no account sign-in, setup wizard, change of services, API key, VPN management or background polling.

- Farpane reads `tailscale status --json` from the installed program, started directly with fixed arguments, without a shell and without searching the working directory. Output is bounded to 4 MiB and runtime to 5 seconds. The child is cancelled and reaped.
- The program is run only from Program Files, where writing takes an administrator. Its signature is not checked, and a version in another place is not found.
- Permitted macOS candidates are shown, this PC is excluded, stale or offline state is labelled, and missing operating system metadata is handled conservatively. The presence of a peer is never equated with the availability of Screen Sharing. The full MagicDNS name is preferred where usable, and a listed private IP address is offered for explicit selection. No email address of an account owner or unrelated account metadata is shown.
- A missing client, a signed-out or stopped service, denied access, changes of the JSON format, or no peers leave manual entry and Bonjour usable. The list of peers is never sent to logs or stored as saved profiles. Candidates are handled as in N2.

### N7. Links and portable profiles

A file has one address, as a Mac has. Names with characters that do not show are refused, since they can make one name look like another.

#### Links

Farpane accepts pasted links such as `farpane://studio.local`, `farpane://[2001:db8::4]:5900?picture=smooth` and `vnc://studio.local:5900`, with an optional trailing slash. Only `farpane` accepts one optional `picture` value from `auto`, `smooth`, `standard` and `exact`. The port is a TCP port; there is no conversion of VNC display numbers. **Copy link** leaves out the user and all secrets, and says that the address is included.

- A link is limited to 2048 UTF-8 bytes. Parsing is strict, with one canonical interpretation and the address validator of N1. Credentials, userinfo, fragments, other paths, unknown or repeated parameters, percent-encoded delimiters, control characters, backslashes and command-line switches are rejected. Version 1 requires no percent escapes. Unknown inputs are not opened externally.
- Only `farpane://` is registered with the Windows shell, per user, with explicit opt-in and correct quoting. The system's VNC handler is not taken over. Exactly one opaque link argument is passed through a dedicated launch path. Extra arguments are rejected before command-line flags are processed, a settings folder is chosen or anything is forwarded to the first instance. The receiving instance validates the link again. Only associations owned by that installation are cleaned up, and Farpane Test is kept isolated. The installer's box for opening such links is off by default.
- A first argument that starts with `farpane:` is always read as a link, so a Mac that is itself called `farpane` cannot be opened with a port from the command line. It can be typed in the window.
- Opening a link always shows a fresh, inert preview. It causes no background DNS, discovery, sign-in or loading of saved credentials, does not match an existing profile automatically and does not change another open session. A confirmed proposal opens an unsaved draft, and **Connect** remains a separate action of the user. A link does not discard an edited form, bypass notices about migrated settings or revive a pending confirmation of a deletion. A link that starts Farpane opens an empty form behind its preview, and not the last Mac, so that nothing is looked up.

#### Portable profile, version 1

One UTF-8 JSON file for each Mac, opened and saved through file pickers, with the extension `.farpane.json`. No file association is required. The format is a separate allowlist, never a serialization of the local settings.

```json
{
  "format": "farpane",
  "version": 1,
  "name": "Studio",
  "address": "studio.local",
  "picture": "auto"
}
```

- Exactly the fields above are required, with one supported picture value. The document is limited to 64 KiB before parsing, the name to 128 characters and the address to 512 UTF-8 bytes. Duplicate keys, unknown fields, invalid UTF-8, control characters, trailing data, invalid address syntax and unsupported versions are rejected. Referenced files or URLs are not followed. Export goes to a confirmed destination with the normal protection against overwriting.
- The file holds no passwords, user names, vault references, IDs, keys, fingerprints, trust decisions, clipboard settings, lock actions, local paths, arguments for programs or monitor history. Farpane warns that names and network addresses can be sensitive, shows the address and the requested picture before saving, and offers to rename or cancel on a collision. It never merges into an existing Mac.
- Only **Save as new Mac** writes settings. It generates fresh local IDs, uses safe defaults, stores no credentials and turns the clipboard off. Importing does not look up screens. The user can review and connect later.

### N8. Directory accounts

**State: not tested**, as no directory was available. A Mac that does not offer SRP is explained without protocol numbers.

This is verification of the existing sign-in with a Mac account: no directory bind, service that collects credentials, Kerberos, single sign-on or cloud identity provider. The deliverable is a redacted compatibility matrix and help text for troubleshooting. Support for an environment must not be claimed from a simulated directory response. A test must follow these rules:

- It uses a test account that an administrator approved, in permitted test windows, and it respects the lockout policy.
- It does not generate variants of user names or try passwords in a loop.
- It preserves the identity that the user entered, and tells the configured directory apart from an ordinary local account.
- Personal names, domains and raw captures stay out of git.

[TESTING.md](TESTING.md) has the matrix and the steps for an administrator.

### N9. VPNs and Tailscale as a network

**State: not tested**, as no VPN was available.

There is no special transport: normal saved addresses and the existing picture settings apply. A route that fails cannot lower the requirements for authentication. A failed UDP stream must not cost a working TCP picture, and a loss of only the sound must not restart the video. There are no VPN heuristics of Farpane's own, no throughput benchmark service and no automatic VPN switching. Farpane does not promise a bandwidth tier, report playback as heard from packet counts alone, or infer the type of VPN from the round-trip time. [TESTING.md](TESTING.md) has the matrix and the exercise.

### Reference material

- [Apple Screen Sharing settings](https://support.apple.com/en-gb/guide/mac-help/mh11848/mac) and [one-time permission and directory access](https://support.apple.com/en-mt/guide/remote-desktop/apdfab787da/mac) describe host options. None establishes compatibility with Farpane's security requirements.
- [Apple local host names](https://support.apple.com/en-lamr/guide/mac-help/mchlp2322/mac), [Bonjour discovery](https://support.apple.com/en-ca/guide/remote-desktop/apdc285b269/mac), [DNS-SD](https://www.rfc-editor.org/rfc/rfc6763.html), [mDNS](https://www.rfc-editor.org/rfc/rfc6762.html) and [Windows DNS-SD](https://learn.microsoft.com/windows/win32/api/windns/nf-windns-dnsservicebrowse) inform N1 and N2.
- [Apple's network requirements for High Performance](https://support.apple.com/en-jo/guide/mac-help/mchl1883115d/mac) and [section 4](#4-modes-picture-and-sound) guide N3 and N9.
- [Tailscale CLI](https://tailscale.com/docs/reference/tailscale-cli), [MagicDNS](https://tailscale.com/docs/features/magicdns) and [connection types](https://tailscale.com/docs/reference/connection-types) inform N6 and N9. The JSON of the command line depends on its version.
- [Microsoft's guidance on URI activation](https://learn.microsoft.com/en-sg/windows/apps/develop/launch/handle-uri-activation) explains why N7 treats every activation as untrusted.

## 7. Linux

### State

Linux x86-64 is the second client system. The same application builds and runs there. Its files come with the first release, as a preview. Standard and Exact work, and so do Smooth and the Mac's sound when FFmpeg's libraries are in the `ffmpeg` folder beside the program, where the packages put their own. Passwords are kept, text on the clipboard goes both ways, and Macs on the network are found. The maintainer has used it with a real Mac on GNOME, on Wayland and on X11, but not by a list of checks. [TESTING.md](TESTING.md) has what was tried on which desktop and card, and [BACKLOG.md](BACKLOG.md) what is left.

It is packaged as an AppImage, a .deb, an .rpm and a .flatpak with the same program, all built on Debian 13 by `installer/linux/build.sh`, for Debian 13, Ubuntu 26.04 and 26.10, Linux Mint 27, Pop!_OS 26.04 and Fedora 45. The packages have FFmpeg's libraries where no other program finds them, ask the system for what else Farpane needs, and use the system's libva and graphics drivers. The .deb and the .rpm do not update themselves. Linux ARM64 is deferred until demand and test hardware justify it.

The Flatpak, `dev.wapenshaw.farpane`, has the program and FFmpeg of the .deb, made by `installer/linux/flatpak.sh`. Everything else comes from the runtime `org.freedesktop.Platform`, which Flatpak fetches from Flathub. Its settings are in `~/.var/app/dev.wapenshaw.farpane/data/farpane`, apart from those of the other packages, so that name must not change once it is released. It may use the network, the graphics card, sound, the keyring, the desktop's notifications and screen saver, and Avahi. It may write to the folders for downloads and pictures, and only read the rest of the home folder and drives under `/media` and `/run/media`, as GPUI is told only the path of a file that is dragged onto the Mac. It differs from the other packages in three ways: **Find Macs** cannot ask Tailscale, `--x11` works on a Wayland desktop only with `flatpak run --socket=x11`, and updates come from the release page.

Windows stays the reference. CI builds, lints and tests both systems, but its Linux runner has no desktop, so launching on a real compositor and checking scaling, shortcuts, the clipboard and devices are manual runs.

### Display support policy

One Linux x86-64 executable ships with both of GPUI's display backends. It prefers native Wayland when both displays are offered, and uses the X11 backend on X11 and through XWayland. The option `--x11` forces X11, which gives users a way around a Wayland fault and makes XWayland runs repeatable. A Wayland socket that is named but does not answer must not keep Farpane from opening on X11.

| Environment | Support target | What it asks for |
|---|---|---|
| GNOME on native Wayland | First class | The full supported workflow, verified and optimized on real hardware |
| KDE Plasma on native Wayland | First class | The same checks, run independently, including compositor-specific behavior |
| Native X11 | Compatibility | Essential sessions verified and limitations documented |
| XWayland | Compatibility | The X11 client under a Wayland compositor, reported separately |

These are targets. Wayland faults come first, and what is missing only on X11 or XWayland does not hold back a Wayland release. Farpane detects what the current session permits, including changes during use, and accepts the compositor's placement of a window where exact positioning is unavailable.

### Structure

There is one Rust workspace with shared views and session policies, and one Home, Desktop, session engine, input policy and rendering design. Platform differences sit in small adapters beside the code that uses them. Checks for the operating system must not enter protocol parsing or trust decisions, and session logic is not forked per platform.

### Storage and passwords

- The data folder is `$XDG_DATA_HOME/farpane`, or `~/.local/share/farpane` without that variable. It holds the same files as on Windows, and `--folder` works the same way. Linux has other customs for some of it, such as `$XDG_STATE_HOME` for logs and `$XDG_CONFIG_HOME` for settings. One folder is preferred, so that `--folder`, a backup and a question about what Farpane keeps have one answer.
- Passwords are kept by a Secret Service provider, found by three attributes. Those attributes must not change once Farpane for Linux is released.
- When the service is locked, absent or declined, the user types the password each time. Passwords never go into a file, and plaintext storage is never a fallback.
- The rules of [section 5](#5-session-and-trust-rules) for saving, deleting and protecting settings and passwords apply.

### Graphics, video and sound

GPUI image tiles draw every mode. FFmpeg decodes on an NVIDIA card, on an Intel card through VA-API, or in software, and the result is copied into images on the processor. Sound goes through ALSA's library, which PipeWire and PulseAudio serve.

- That is enough for Smooth where up to 1920 × 1080 is shown, and not above it ([TESTING.md](TESTING.md)). A picture that the window shows at half its size or smaller is made at half its size, each pixel the mean of four, as there is then a quarter as much to cut and upload. Where more is shown, a layer of its own for the picture is still a candidate (L3).
- Software decoding does not keep up at 3840 × 2160.
- Nothing is promised for AMD cards, which take the same VA-API path as Intel and were never tried, nor for 4:4:4 decoding on a card.
- Support is published by tested device, driver, format and backend. Unknown combinations stay unverified. A decode route is enabled only after a real sample check, and unavailable features are marked clearly. 4:4:4 is never silently converted to 4:2:0 to make presentation easier.

The rendering design and its alternatives are in [ARCHITECTURE.md](ARCHITECTURE.md).

### What differs from Windows

| Function | On Linux |
|---|---|
| The setting for Windows' own keys | Applies to the Super key and the desktop's shortcuts, such as Alt+Tab. On Wayland the desktop is asked to leave them to the Mac's window. It may refuse or take them back, and then **Press on the Mac** remains. The shortcuts are asked for only while the picture has the keyboard and the Mac takes input, and so only in full screen where the setting says so; Ctrl+Alt+Enter and Ctrl+Alt+Home are a way out. When the desktop gets them back, the Mac lets go of all that is held. On X11 they stay with the desktop, and the settings say so |
| Always on top | No button. A Wayland program cannot ask to be on top, and GPUI offers no way on X11 without another dependency |
| Pointer shape | The desktop's arrow stays, as GPUI cannot show a pointer of any shape |
| Pictures on the clipboard | To the Mac only ([rule 7](#rule-7-view-only-clipboard-and-files)) |
| Copies marked as secret on this PC | Sent like other text, as GPUI does not tell of the mark. The choices that send to the Mac say so. Supporting the mark would take a changed copy of a large part of GPUI, which was turned down |
| Window position | On Wayland the desktop decides where a window opens. Size and full screen come back on both backends |
| Staying awake | The desktop is asked for no screen saver while a Mac's window is visible, and decides itself whether that also keeps the PC from sleeping |
| Finding Macs | Through Avahi |
| Fallback messages | Desktop notifications instead of message boxes |
| Updates | The AppImage updates itself. The .deb, .rpm and .flatpak are sent to the release page ([section 8](#8-updates-versions-and-releases)) |

## 8. Updates, versions and releases

### Updates

A build that was given the address of a feed asks the feed for a newer version a few seconds after it starts, then once a day, and when the user clicks **Check for updates**. A setting turns the automatic check off. A build without an address, as every build is until the feed has a public one, only opens the release page. A development build asks only on a click.

#### Asking

There is one feed with one channel, over HTTPS, with `Farpane/<version>` as the only thing that says who asks. No cookies and no proxy are used, neither the one set in Windows nor `HTTPS_PROXY` and its like. One check ends within 30 seconds, whatever the network does. With `FARPANE_ONLY_HERE=1`, nothing beyond this PC is asked.

#### Trust

Farpane takes only an update that is signed with the key of its releases. The public half is built in. So whoever can change the feed or the files of a release, and no more than that, cannot decide what is installed. Whoever can run the workflow on `main` with its secrets can.

- The Ed25519 signature is of the version, the system, the size and the SHA-256 of a file. An older file cannot be offered as a newer one, nor the file of another system. The date and the notes are not signed, and are only shown.
- An update without a good signature is not offered, and the user is told so.
- A file is kept only if it has the size and the SHA-256 that the feed says, and only for a version newer than the running one. It is checked again right before it is run, and deleted if it differs.
- On Linux the file lies in a folder `.Farpane-update` beside the AppImage, which Farpane makes for the update and removes after it. Only the user gets into that folder, so nobody else can exchange the file between the last check and the rename, and whatever has the file's name in there is an earlier update that may be deleted. If something else has the folder's name, or the folder is open to others or is a link, it stays as it is and Farpane sends the user to the release page.
- The file is made anew, and stays open and locked until it is in place, as several Farpanes can run from one AppImage.
- The private key is a secret of the workflow, and the maintainer keeps a copy. If it is lost, the copies that are out refuse every later update, and their users have to download the next version by hand. What is signed never changes its form, for the same reason.

#### The user decides

Nothing is downloaded before the user asks, and nothing is installed before the user asks again. While a Mac is open, is being signed in to or is still being closed, installing is not offered. Installing also waits for changes that could not be saved and for passwords that are still being kept.

#### Installing

- **Windows.** A copy that the installer made runs the newer installer without its wizard, ends once that installer says that it runs, and is started again with the same `--folder`. The tasks of the last installation stay. Windows may refuse to run the installer; Farpane then stays and says that the update could not be started.
- **Linux.** An AppImage in a folder that can be written to puts the new one in its place and starts it.
- **Other copies**, including those of the .deb, the .rpm and the .flatpak, are sent to the release page, as only the system's package manager may replace those.

#### The feed

The feed is JSON. Unknown fields are ignored, and a system without an entry has no update.

```json
{ "version": "1.1.0", "date": "2027-01-15", "notes": ["A line about it"],
  "files": { "windows-x86_64": { "url": "https://…/Farpane-1.1.0-x64.exe", "size": 123, "sha256": "<64 hex digits>", "signature": "<128 hex digits>" },
             "linux-x86_64": { "url": "https://…/Farpane-1.1.0-x86_64.AppImage", "size": 123, "sha256": "…", "signature": "…" } } }
```

`installer/build.ps1` and `installer/linux/build.sh` say how the address is given to a build, and how they write a system's part of the feed. `installer/release.ps1` joins the parts and signs them.

### Installers and packages

On Windows there is an installer, which also builds as a separate test edition and carries Farpane's icon and all licenses, and a portable zip ([rule 8](#installer-and-portable-zip)). The program, the uninstaller and the installer are signed. [Section 7](#state) has the Linux packages.

### Terms for the video and sound formats

FFmpeg's license covers its code. HEVC and AAC may also be covered by patents, which is a separate question. As decided on 30 December 2026, the software decoders for both stay in the release files, as many other free programs give them out too.

### Versions and releases

As decided on 30 December 2026:

- The first public release is 1.0.0. After it, a release that only fixes raises the last number, and one with something new raises the middle one. The first number is raised only for a change that breaks something for users, which its commit marks with `!`. A version is three numbers and nothing else, as Farpane, the installer and both package formats compare them.
- The version stands once in `Cargo.toml`, and nobody raises it by hand. release-please reads the commits since the last release and keeps a pull request open with the next version and its changelog. Merging that is the decision to release.
- A release has, for Windows, the installer and the portable zip, with FFmpeg's source beside them. For Linux it has the AppImage, the .deb, the .rpm and the .flatpak, which have that source inside. `SHA256SUMS` and the feed for updates come with them.
- GitHub builds all files (`.github/workflows/release.yml`), on its own machines only. Nothing is built or signed on the maintainer's PC. It signs the Windows program, its uninstaller and the installer with Certum's certificate for open source, which stays in Certum's cloud. What signs in to it is in the environment `windows-signing`, which only a run on `main` can use, and no crate's build script runs while files can be signed. A release without a signature is not built. For each file GitHub also records where it was built, as a signed attestation.
- The package for the Microsoft Store is made out of the same files, and submitted after the release ([MICROSOFT_STORE.md](MICROSOFT_STORE.md)). It is not on the release page. Flathub is a later question (L6 there).
- Everything goes into a draft. `installer/check-release.ps1` compares the draft with `SHA256SUMS` and the feed, file by file, and publishes it only if all of it fits. The workflow does that at its end, so merging release-please's pull request publishes the release. The button on GitHub's page checks nothing and is not used. If something fails, the draft stays, and a run by hand with its tag builds all its files again. The files of a published release never change.
- A test build is for trying one change. It is a run of the workflow by hand with **test** ticked, from any branch. It gives a pre-release `test-<number>` whose files have that in their names, and Farpane shows `1.0.0+test.<number>`. It is not signed, uses no secret and has no feed, and neither installed copies nor the website see it. It installs over a Farpane of the same version, and is offered the next release.
- The website goes live with a release or by hand. A change to it on `main` is only built.
- In a private copy of the repository, none of this runs by itself. The workflow then only builds, when it is started by hand.

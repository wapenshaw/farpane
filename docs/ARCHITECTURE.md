# Farpane architecture

This document explains how Farpane is built and why it is built that way. It is written for someone who is about to change the code. It follows the data from the first byte on the network to the pixel on the screen, and a key press on its way back to the Mac.

[SPEC.md](SPEC.md) says what Farpane must do. [TESTING.md](TESTING.md) has the measurements behind many of the numbers below. A name in `code style` is a name in the source, so it can be searched for.

## Contents

1. [Overview](#overview)
2. [Crates and their boundaries](#crates-and-their-boundaries)
3. [Processes, threads and queues](#processes-threads-and-queues)
4. [Who owns what](#who-owns-what)
5. [The protocol](#the-protocol)
6. [The life of a session](#the-life-of-a-session)
7. [Pictures over TCP](#pictures-over-tcp)
8. [Video and sound over UDP](#video-and-sound-over-udp)
9. [Decoding](#decoding)
10. [Drawing](#drawing)
11. [Changing and replacing sessions](#changing-and-replacing-sessions)
12. [Input](#input)
13. [Clipboard](#clipboard)
14. [Files](#files)
15. [Settings and passwords](#settings-and-passwords)
16. [Finding and checking Macs](#finding-and-checking-macs)
17. [Updates](#updates)
18. [Log, statistics and diagnostics](#log-statistics-and-diagnostics)
19. [Windows and Linux](#windows-and-linux)
20. [Unsafe code](#unsafe-code)
21. [Builds and releases](#builds-and-releases)
22. [How the design is tested](#how-the-design-is-tested)
23. [Upgrading GPUI](#upgrading-gpui)
24. [Where changes belong](#where-changes-belong)

## Overview

Farpane is one desktop program. It speaks Apple's variant of the VNC protocol to the Screen Sharing service that every Mac has. There is no helper on the Mac, no relay and no account. Everything that a helper would do, such as recovering from a lost network or protecting a password, is therefore done in the client.

```mermaid
flowchart TB
    SS["The Mac's Screen Sharing service"]
    TCP(["TCP 5900<br>control, pictures, keys, pointer, clipboard, files"])
    UDP(["UDP 5900 to 5902<br>video of Smooth, and all sound"])
    SS <--> TCP
    SS <--> UDP
    subgraph Farpane
        S["Session<br>network, order, timing"]
        P[Decoded picture]
        D[Drawing thread]
        UI["GPUI windows<br>controls, input, clipboard"]
        R["Running<br>saved Macs, passwords, exit"]
        S --> P --> D
        UI <--> S
        R <--> UI
    end
    TCP <--> S
    UDP <--> S
    D --> Screen[Screen]
    UI --> Screen
```

Four requirements explain most of the structure:

- **Closing the start window must not end a session.** So saved data and the decision to exit belong to an object that outlives every window.
- **Replacing a connection must not close the Mac's window.** So a window is not a connection. It owns one, and can swap it for another.
- **Skipping a paint must not break the decoder.** Both kinds of compressed picture build on what came before. So everything is decoded in order, and only the drawing may skip.
- **What the user withdrew must not happen later.** Work that is still on its way, such as a clipboard read or a late connection, carries a number, and it is thrown away if that number is no longer the current one.

## Crates and their boundaries

An arrow points from a crate to one that it uses. Dotted arrows are used only by tests and benchmarks.

```mermaid
flowchart TD
    App[farpane] --> Session[farpane-session]
    App --> Canvas[farpane-canvas]
    Session --> Protocol[farpane-protocol]
    Session --> Media[farpane-media]
    Canvas --> Protocol
    Probe[farpane-probe] --> Session
    Probe --> Protocol
    Fake[fake-mac] --> Protocol
    App -.-> Fake
    App -.-> Protocol
    Session -.-> Fake
    Canvas -.-> Session
    Canvas -.-> Media
    Canvas -.-> Fake
    Probe -.-> Fake
```

| Crate | What it does | What it must not do |
| --- | --- | --- |
| [farpane-protocol](../crates/farpane-protocol/src) | Builds and reads messages, signs in, encrypts and decrypts records, puts video packets together | Open a socket, start a thread, use the clock on its own or contain `unsafe`. Callers hand it bytes. This makes damaged and cut messages easy to test |
| [farpane-media](../crates/farpane-media/src) | Loads FFmpeg, decodes video and sound, plays sound | Know about sessions or windows. FFmpeg is loaded only here, so Standard and Exact work without it |
| [farpane-session](../crates/farpane-session/src) | Runs one connection on threads of its own: order, timing, flow control, reconnect rules, file copies, the decoded picture | Depend on GPUI. A test can run a whole session without a window |
| [farpane-canvas](../crates/farpane-canvas/src) | Draws a decoded picture, and maps between points in the window and pixels on the Mac | Own a connection. Otherwise a change of the renderer would be a change of the network code |
| [farpane](../crates/farpane/src) | Windows, saved Macs, passwords, what the user wants, and everything that differs between systems | Decide about protocol details or decoding |
| [fake-mac](../crates/fake-mac/src) | A scripted Mac for tests | Reuse the client's sign-in, record or media protection code. If both ends shared it, one mistake would pass on both |
| [farpane-probe](../crates/farpane-probe/src) | Experiments against a real Mac, whose results are in TESTING.md | Be used by the program |

The program is the only place that knows both the session and the canvas, and it connects them.

`fake-mac` does share a few things with the client: some constants, among them the SRP group `N4096`, the reader for clipboard archives and the sizes of video strips. Everything that protects a connection is written twice.

### Why these technologies

| Choice | Reason |
| --- | --- |
| Rust | Lengths, offsets and keys come from another computer. Everything that reads them is safe Rust |
| GPUI | Draws the whole interface on the graphics card, and has backends for Windows, Wayland and X11. The version is pinned to 0.3.0 |
| Threads instead of async in the session | A session has few activities, and each one blocks on one thing: a socket, a decoder or a queue. Decoding is processor work that would block an async executor anyway. The interface uses GPUI's own executor |
| FFmpeg | By default the Mac sends 8-bit HEVC in 4:4:4 with full range. [Microsoft's own HEVC decoder](https://learn.microsoft.com/en-us/windows/win32/medfound/h-265---hevc-video-decoder) documents 4:2:0 only, and [its AAC decoder](https://learn.microsoft.com/en-us/windows/win32/medfound/aac-decoder) does not list AAC-ELD. So the decoders of Windows are not enough |
| `rustls` with `ring` for updates | One small TLS stack, with certificates checked by the system |
| A JSON file for settings | There is one writer and little data. A database would need a migration and solve no problem that exists |

## Processes, threads and queues

### Start

[main.rs](../crates/farpane/src/main.rs) starts things in an order that protects the settings:

1. On Linux, limit the C library to two memory pools before any thread exists (`linux_memory::share_pools`). With more pools, each session left memory behind.
2. Read the command line (`Given::read`). A first argument that starts with `farpane:` is always a link and is taken apart before the ordinary arguments, so that a link can never carry an option.
3. Decide on the settings folder: `--folder`, else `data` beside the program for a portable copy, else a folder of its own for Farpane Test, else the usual one. A debug build refuses to start in the usual one.
4. Honor `FARPANE_ONLY_HERE=1` with `address::stay_here()`, which cannot be undone in the same process.
5. Claim the folder ([instance.rs](../crates/farpane/src/instance.rs)). A second Farpane hands its arguments to the first and ends. The first has to be known before anything is written.
6. Move files from the folder of earlier versions ([folders.rs](../crates/farpane/src/folders.rs)). The old folder is claimed as well, since an old version could still be writing there.
7. Start the log, delete old logs and statistics, prepare the updater and the password store.
8. Choose the display on Linux ([displays.rs](../crates/farpane/src/displays.rs)). GPUI panics on a Wayland socket that nobody answers, so Farpane connects to it first and falls back to X11.
9. Start GPUI, create the one `Running` and open the start window.

**One Farpane for each folder.** On Windows the claim is a named pipe. Its name has a hash of the folder, `FILE_FLAG_FIRST_PIPE_INSTANCE` makes sure that it is the first, and other computers are refused. On Linux it is a lock on `instance.lock`, with the socket `instance.sock` beside it that only carries the arguments. A second Farpane sends one JSON line and waits for one byte. After 5 seconds it tells the user that the first one does not answer. It goes on waiting until an answer comes or the user closes that message. It never sends the same request twice after that.

### Exit

GPUI runs with explicit quitting: the program does not end because a window closed. `Running` decides ([Who owns what](#who-owns-what)) and sends `News::Done`. Then `main` ends the pipe or socket, so that a waiting second Farpane can take over, waits for every session that still closes (`wait_for_closes`), and on Linux starts the replaced AppImage last of all.

If the system shuts down, GPUI's quit hook still notes which passwords are in doubt and writes the settings once more.

### Threads

| Thread | Number | What it does | When it ends |
| --- | --- | --- | --- |
| Interface | 1 | All windows, `Running`, every decision about saved data | With the program |
| `drawing` | 1 for each Mac's window | Waits for a picture, uploads it, presents it. Serves one session after another | With the window |
| `session N` | 1 for each connection | The owner: the only thread that writes to the Mac's TCP connection. Handles input, settings, clipboard and files in order | When the connection ends |
| Reader | 1 for each connection | Reads and decrypts records into the queue | At the end of the stream |
| Decoder | 1 for each connection | Reads messages from the queue, decodes pictures over TCP | With the stream |
| Hearing | 1 for each connection | Notices every 250 ms whether the Mac fell silent | With the connection |
| Video, receiving | 1 for each video stream | Decrypts packets, puts pictures together, sends reports | With the stream |
| Video, decoding | 1 for each video stream | Owns the FFmpeg decoder | With its queue |
| Sound | 1 for each sound stream | Decodes sound and feeds the player | With the stream |
| Player | 1 for each speaker | Hands samples to WASAPI or ALSA on time | With the speaker |
| UDP socket | 1 for each local address and port, shared by all sessions | Reads packets and sorts them by sender | With the last session on that port |
| File copy | 1 for each drop or download | Waits for the disk, so that nothing else has to | With its copies |
| `closing` | 1 for each session that closes | Says goodbye and locks the Mac if asked | After at most about 6 seconds |
| `check` | 1 for each connection check | Name, TCP and greeting | After at most 15 seconds |
| `farpane-passwords` | 1 | Every call to the password store, one at a time | With the program |
| `system keys` (Windows) | 0 or 1 for each window | The low-level keyboard hook | When the window loses the focus |
| `farpane-update`, `farpane-update-read` | While updating | Asks, downloads, checks | With the operation |
| `nearby`, `nearby-avahi`, `tailscale` | While **Find Macs** is open | Discovery | When the panel closes |

These are the main ones. A few more belong to a single part: the pipe or socket for a second start, the thread that keeps a Linux computer awake, and short ones that write the taskbar's list or try the decoders.

The interface thread never waits for a network, a disk or another program, with three known exceptions:

- It writes the settings file, which is small.
- On Windows it puts copies on the clipboard. If another program holds the clipboard, it tries again for about 0.1 seconds.
- On Linux, GPUI reads the clipboard on this thread, for up to 4 seconds (L4 in [BACKLOG.md](BACKLOG.md)).

### Queues

Each queue has a limit or a reason for having none, and each one treats a reader that is too slow in a way that suits what it carries. One rule for all of them would be wrong: a missed pointer position does not matter, a missed key release leaves a key held on the Mac, and a missed video picture spoils the next ones.

| What waits | From, to | Room | If it is full | At the end |
| --- | --- | --- | --- | --- |
| Data from the Mac ([flow.rs](../crates/farpane-session/src/flow.rs)) | Reader, decoder | 256 MiB in at most 16,384 pieces | The reader stops, and TCP holds the Mac back. Long before that the Mac is asked to pause ([Pictures over TCP](#pictures-over-tcp)) | What waits is forgotten. The reader goes on to the end to see how it ended |
| The picture ([screen.rs](../crates/farpane-session/src/screen.rs)) | Decoder, drawing | 1 picture with up to 32 changed areas | The newest replaces it, and the areas become one around them all | `Screen::close` wakes the drawing thread |
| Notes to the owner ([session.rs](../crates/farpane-session/src/session.rs)) | Window and the session's other threads, owner | No limit | Pointer moves that follow each other become one. Nothing overtakes a click or a key. A write that the Mac does not take for 20 seconds ends the session | What waits is still sent, then everything held is released |
| Events of a session | Owner, window | No limit, as none may be lost | Progress of copies is limited to ten a second | None comes after the close |
| UDP packets ([udp.rs](../crates/farpane-session/src/udp.rs)) | Socket, video or sound | 8 MiB in the system, then 8,192 packets for each port of a session | The newest are lost, as on the network | Goes with the session |
| Pictures to decode ([video.rs](../crates/farpane-session/src/video.rs)) | Receiving, decoding | 60 pictures, or 32 strips | All are passed over up to the next keyframe, which is asked for | The decoder ends with its queue |
| Sound ([playback.rs](../crates/farpane-media/src/playback.rs)) | Sound thread, player | 400 ms | It is cut back to the reserve of 60 to 240 ms | Dropped with the speaker |
| Files from the Mac | Decoder, copy | 8 MiB for all copies | The decoder waits, and with it the picture and then the Mac | A stopped copy leaves nothing unfinished |
| Files to the Mac | Copy, owner | About 64 KiB, and up to 128 KiB in the socket | The copy waits, so a key never waits behind more than that | As above |
| Tiles, where there is no layer | Drawing, window | 1 picture | The drawing thread waits, then takes the newest | Ends with the window |

## Who owns what

| Owner | Lives as long as | Decides |
| --- | --- | --- |
| `Running` ([running.rs](../crates/farpane/src/running.rs)) | The program | Saved Macs, unsaved changes, passwords, which windows are open, which sessions still close, warnings, updates and the end |
| `Home` ([home.rs](../crates/farpane/src/home.rs)) | The start window | What is selected, a new Mac that is not saved yet, typed text, sign-in, discovery |
| `Desktop` ([desktop.rs](../crates/farpane/src/desktop.rs)) | The window of one Mac | The current session, drawing, sound, held keys, the window's shape. Carries out what `Lifecycle` decides |
| `Lifecycle` ([lifecycle.rs](../crates/farpane/src/desktop/lifecycle.rs)) | The window of one Mac | Which attempt counts, what a failed change takes back, when to try again, whether input may go |
| `Session` ([session.rs](../crates/farpane-session/src/session.rs)) | One connection | What is sent, in which order, and what is still allowed |

`Running` is one GPUI entity that is kept in a global, so it exists without any window. `Home` keeps a strong handle to it. A `Desktop` gets a callback, `Tell`, that is tied to the ID of its Mac.

Three kinds of number are easy to confuse. The **ID** of a saved Mac says which Mac. The **attempt number** in `Lifecycle` says which connection attempt, so that a late answer of an earlier one is ignored. The **close number** says which close, so that a late answer and the timeout for it cannot both count.

### One writer for saved Macs

A window never writes a Mac's settings. It reports a small fact, such as `Told::Zoom` or `Told::Place`, and `Running::change` applies a closure to the Mac as it is saved at that moment.

This replaced windows that wrote their own copy of a Mac. A rename in the start window could then undo a zoom that the other window had just saved. With one writer and changes instead of copies, the order does not matter: the last change to a field wins, and it touches no other field. A report about a Mac that was deleted meanwhile does nothing.

A `Desktop` still has its own copy of the settings, since a session runs with what was set when it opened. That copy is never written back.

### Closing the last window

```mermaid
sequenceDiagram
    participant D as Desktop
    participant R as Running
    participant S as Closing thread
    participant H as Start window or message box
    D->>R: Told::Left with the session and whether it locks
    R->>S: Close, with a number
    Note over D,R: The window can disappear now
    S-->>R: Locked, or not, or no answer in 10 s
    opt There is a warning
        R->>H: Show it
        H-->>R: It was shown
    end
    Note over R: Wait for other closes and for the look at the monitors
    R->>R: Write what is not saved yet
    opt The disk refuses
        R->>H: Try again, or close without saving?
    end
    R->>R: News::Done
```

The close is registered before the window goes. If it were done after GPUI has ended, a warning could no longer be shown.

`Running::end_if_done` asks `unfinished()`, which looks in this order: a warning that nobody has seen, a password that is still being kept or deleted (for at most 45 seconds), a change that is not in the file. The updater asks the same function before it installs, so there is one definition of "nothing is lost if Farpane ends now".

**No answer is not an answer.** If a session that was to lock its Mac says nothing within 10 seconds, the Mac counts as not locked, and the user is told. It cannot be known to be unlocked either, so the message says "may".

**The look at the monitors.** After a virtual screen, macOS needs a moment to bring its own monitors back. Farpane waits 5 seconds, signs in once more, compares, and gives up after 30 seconds in all. It does nothing if the Mac was opened again or its address or user changed.

[Warnings](../crates/farpane/src/running/warnings.rs) remember whether each one is waiting, on the screen, shown before or failed. Without the difference between "on the screen" and "shown before", an old lock warning could hide a newer one about monitors and open the start window again and again. If no start window can open, [a message of the system](../crates/farpane/src/message_box.rs) shows them, on a thread of its own, and it settles only the warnings that it was given.

## The protocol

Apple's Screen Sharing began as VNC (RFB) and has its own version number, `RFB 003.889`, its own sign-in, encryption, encodings and a separate media path. The byte layouts are in [farpane-protocol](../crates/farpane-protocol/src), in one file for each subject. What follows is the order of things and the parts that are not obvious.

### Sign-in

```mermaid
sequenceDiagram
    participant F as Farpane
    participant M as Mac
    M->>F: RFB 003.889
    F->>M: RFB 003.889
    M->>F: Sign-in types it offers
    Note over F: Type 36 has to be there, or it ends
    F->>M: Hello with the user name
    M->>F: Group, salt, iterations, server key
    Note over F: Checks all of them, then derives the key
    F->>M: Client key and proof
    M->>F: Proof of the Mac
    Note over F: Checks it before it reads anything else
    M->>F: Result
    F->>M: First message, asks for a choice of session
    M->>F: Desktop size, abilities, name
    F->>M: Start encryption
    M->>F: A new key, wrapped in the session key
    Note over F,M: Everything from here is in encrypted records
```

- **Which types.** The program always signs in with type 36 (SRP). The protocol crate also knows type 33, an RSA envelope around the same SRP exchange, which only the probe uses. `Method::select` wants type 36 in the Mac's list for both. The list arrives unprotected, so an impostor could leave SRP out. Farpane then ends the attempt and offers nothing weaker.
- **SRP** ([srp.rs](../crates/farpane-protocol/src/srp.rs)) uses SHA-512 and only three groups, `N2048`, `N3072` and `N4096`, with their usual generators. A server key of zero or outside the group, and an iteration count above one million, are refused before the slow derivation (PBKDF2) starts. Otherwise a stranger could keep the processor busy.
- **The session key** can be had only from `Response::verify`, which compares the Mac's proof in constant time. Code that forgets the check does not compile, as it has no key.
- **`proof_sent`** is set just before the proof is written. From then on a lost connection may count as a wrong password on the Mac, so it is not tried again by itself.
- **Abilities.** The Mac lists the messages that it accepts. Farpane needs encryption, protected input and gestures, and ends with a clear message if one is missing.
- **Someone at the Mac.** Farpane always sets the flag `OFFER_CHOICE`. If the Mac then says that somebody is logged in, `ask_to_share` asks that person. Only an answer that says yes goes on.

### Encrypted records

Once encryption starts, there is no way back: `Encrypted` consumes `Clear`, so the type of the connection changes. The wait for the Mac's key has one deadline that no other message extends.

A record ([record.rs](../crates/farpane-protocol/src/record.rs)) is a length and AES-128-CBC data. Inside are the length of the content, the content, zeros up to a multiple of 16, and a SHA-1 of a running number and all of that.

- Each direction has one chain and one number for the whole session. A record that is missing, repeated or changed makes the checksum wrong, and that ends the session for good.
- The checksum has no key. That is Apple's design, and the reason why Farpane says "encrypted" and not "tamper-proof".
- A long message continues in the next record. Nothing is handed out before its record was checked.
- An end between two records is a clean close. An end inside one is a fault. The difference tells a lock that worked from a connection that broke.

Pointer clicks are encrypted once more on their own (`InputCipher`), as the Mac asks for it.

### Messages

| Subject | To the Mac | From the Mac |
| --- | --- | --- |
| Picture | Encodings `0x02`, request `0x03`, push `0x09`, scale `0x08`, pixel format `0x00` | Update `0x00` |
| Displays | Show one `0x0d`, virtual screen `0x1d` | A layout, inside an update |
| Input | Key `0x04`, pointer `0x05`, protected click `0x10`, gesture `0x17` | |
| Clipboard | Ask `0x0b`, tell changes `0x15`, archive `0x1f` | Archive `0x1f` |
| Files | Drag `0x20`, copy `0x22` | Dropped `0x1e`, drag `0x20`, copy `0x22` |
| Media | Offer `0x1c` | An answer, inside an update |
| Session | Viewer `0x21`, mode `0x0a`, encryption `0x12` | Status `0x14`, bell `0x02` |

An unknown message ends the session, since its length is not known and everything after it would be misread. An unknown status code is ignored ([rule 9](SPEC.md#rule-9-follow-the-macs-status-messages)).

Some of Apple's input differs from ordinary VNC:

- The buttons are left, right, middle. VNC has left, middle, right.
- Alt goes as Meta. The Mac takes the ordinary keys for Alt and Super as Command.
- A click says how many clicks it is, so a double-click does not depend on the Mac's timing.
- Scrolling is a precise event with phases (`0x17`), and never the wheel buttons of VNC.
- Typing sends the finished character. The Mac adds or takes away Shift and Option to match it.

### Encodings over TCP

An update is a list of rectangles, and each names how it is encoded. Farpane lists what it can take in `ENCODINGS`: raw pixels, zlib, and a number of rectangles that carry no pixels, such as a new layout, the pointer's shape or a key. Standard puts Apple's adaptive encoding in front of the list. Smooth puts the media answer in front, which stops pixels over TCP.

**Zlib** (Exact). All rectangles of a session share one compression stream. None can be skipped, not even one that nobody will see.

**Adaptive** (Standard, [adaptive.rs](../crates/farpane-protocol/src/adaptive.rs)) is close to JPEG and works on tiles of 8 × 8 pixels. A full update describes runs of tiles with one of eight commands: white, copy the previous tile, copy the one above, black and white by a mask, one or two colors, a new tile, a tile from the cache by its number, or the next one from the cache. A partial update refines tiles that were sent in a coarse form. So text is a little soft while something moves and becomes sharp just after.

The Mac encodes against what it believes the viewer has: the tiles that it sent and the cache of up to 65,000 of them. The decoder keeps the same. At a change of size both sides keep the cache, and the picture starts over in black. If it skipped one update, everything after it could be wrong.

### The media offer

Smooth moves the picture and sound to UDP. Farpane sends an offer ([offer.rs](../crates/farpane-protocol/src/media/offer.rs)) with new random keys for each stream and direction, the size, the number of strips, the pixel formats and the most bits a second. The Mac has named its port numbers before that, and it answers the offer with yes or no.

- **One offer at a time.** A second one before the answer is reported to crash the Mac's capture service. The owner keeps count (`Media::outstanding`), and a display change waits for the answer too.
- **H.264 is offered but never used.** The offer lists H.264 and HEVC, as Apple's viewer does, and the Mac then picks HEVC. Smooth takes nothing else: any other video type ends the stream, and there is no fallback to H.264 ([BACKLOG.md](BACKLOG.md) has the reasons). The entry stays because an offer of HEVC alone was never tried with a real Mac. The code that reads H.264 stays for the probe, which asks for it by offering it alone.
- **Pixel formats** are a set of bits. With all of them (63) the Mac sends HEVC in 4:4:4. With 1 it sends 4:2:0.
- **Strips.** Above 8,912,896 pixels a picture does not come as one. Farpane asks for four strips, each a quarter of the height rounded up to 16 rows.
- **The virtual screen** is asked for with a size it may grow to. The Mac refuses anything larger later, so Farpane always says 8192 × 8192.

### Protected media

[srtp.rs](../crates/farpane-protocol/src/media/srtp.rs) opens the packets: AES-256 in counter mode with an 80-bit HMAC-SHA1 tag, and a window of 2,048 packets against repeats. The tag is checked before anything about the sender is remembered, so a forged packet changes nothing. At most four senders are kept.

Reports go the other way in the same protection ([reports.rs](../crates/farpane-protocol/src/media/reports.rs)):

| Report | How often | Why |
| --- | --- | --- |
| Receiver report | Every second, for video and sound | The Mac stops a stream without it |
| Rate report | Every 50 ms | The Mac raises its rate to 60 Mbit/s only while it hears that no packets queue |
| Acknowledgement | For each complete picture | A repair is built from the newest picture that was acknowledged |
| Request for a refresh | After a loss, every 100 ms | The Mac ignores requests for about a second after its last repair, so it has to be repeated |
| Request for a keyframe | If no refresh came for 1.5 s | The last way back to a whole picture |

### Limits on what the Mac says

Every length is checked before memory is taken for it. These are the limits that matter:

| What | Limit |
| --- | --- |
| A message during sign-in | 32 KiB |
| SRP iterations | 1,000,000 |
| A desktop | 64 Mi pixels, and at most 25 displays |
| A compressed rectangle | Its plain size plus 1/64 and 1 KiB |
| A pointer shape | 256 × 256, 1 MiB packed, 64 kept |
| One picture of the video | 32 MiB |
| Clipboard text, picture, unpacked archive | 1 MiB, 32 MiB, 100 MiB |
| One message about files, unpacked | 1 MiB, 4 MiB |
| A dropped folder's path | 64 KiB |

Three things are allowed to be broken without ending the session, as they stand on their own and their length is known: a clipboard archive, a pointer shape and a message about files.

## The life of a session

`Session::start` returns at once and runs the connection on its own thread. The window hears about it through events: `Stage`, `Opened`, `Resized`, `Clipboard`, `Quiet` and so on. `Ended` is always the last one.

### Opening

1. For Smooth, load FFmpeg first. If it is missing, nothing on the Mac has been changed.
2. Wait until no other session or check with this Mac is closing, and until 1 second after the last one ended. The Mac's service quits shortly after its last viewer, and whoever connects just then is cut off.
3. Find the address and connect, with 5 seconds for each address.
4. Sign in and ask for encryption. If the Mac hangs up before the proof was sent, try again for up to 12 seconds. That cannot count as a wrong password.
5. Start the reader, the decoder and the hearing thread. The owner takes over the writing half.
6. For Standard and Exact, choose encodings and ask for the whole picture. When the first layout has settled, turn on pushing and report `Opened`.
7. For Smooth, make the virtual screen if one is wanted, and wait for its layout and for the Mac's ports. Then open the same ports here, start the threads that receive, and send the offer. `Opened` comes once every strip has shown its first picture. Until then the rest would be black, and nobody should click there.

**A virtual screen is made in two steps.** The Mac first gets one of a fixed size, `VirtualDisplay::OPENING`, and the offer for its video. Once the Mac has accepted that offer, Farpane asks for the size that the user wants. The Mac answers with a new layout and new ports, so a second offer follows. Apple's own viewer does the same.

The sound beside Standard and Exact is a second session in Smooth that the program opens (`Access::hear`). It has its own TCP connection and its own UDP streams, watches only, and asks for 1 Mbit/s. The session crate knows nothing special about it. It ends before any session that may be in Smooth begins, since the Mac gives Smooth to one viewer only, and it tries again by itself if the network loses it.

### The owner

One thread, `Owner`, writes everything that goes to the Mac. It takes `Note`s from one queue: input from the window, events from the decoder, reports from the video thread, parts of files. This is what makes the order hold. A copy and the paste that follows it go through the same queue, so nothing can overtake.

It also has a few deadlines, and it waits for the next note or the next deadline, whichever comes first:

| Deadline | Time | Meaning |
| --- | --- | --- |
| `IGNORES_INPUT` | 2.5 s after signing in | The Mac takes input from now on |
| `SWITCH` | 3 s | The Mac did not confirm which display it shows. Go on with what there is |
| `SETTLED` | 250 ms | The window has kept its size, so ask for a picture that fits |
| `RESCALE` | 10 s | No answer about the scale |
| `START` | 20 s | No video, or a change of the screen was not confirmed |

### Early input

A Mac accepts the sign-in and then ignores keys and clicks for about 2 seconds. Farpane keeps them back for 2.5 seconds ([early.rs](../crates/farpane-session/src/session/early.rs)) and then sends them in order, with what was copied in between.

What may be dropped from this queue is decided by one rule: nothing may be left that means something else without what was dropped. So if a copy is taken out because sharing was turned off, everything after it goes too, because a paste behind it would insert something older. If the screen gets another size, clicks go, and so does the typing beside them.

### Silence

The Mac sends something at least every 2 seconds. If nothing at all came for 8 seconds, over TCP or UDP, and nothing is waiting to be decoded, the session is quiet ([hearing.rs](../crates/farpane-session/src/hearing.rs)). It releases everything held, drops what waits and takes no more input until the Mac is heard again. Otherwise a user would type into a frozen picture, and all of it would arrive at once later.

### Closing and locking

`Session::close` can take a moment, so windows use `close_in_background`. The owner first handles what is in its queue. Input that it still holds back, because the Mac does not listen yet, is dropped. Then it releases every key and button, stops copies, and sends the shortcut for the lock screen if that was asked for. Right after signing in it waits first until the Mac listens. Then it closes its half of the connection and waits for the Mac to close the other half.

The answer is "locked" only if the keys were sent and the Mac closed the connection in order within 3 seconds. Without a lock, 0.3 seconds are enough. Everything else is "may not be locked".

What the Mac had sent but nobody has decoded is thrown away. For a large screen in Exact that could be seconds of work for a picture that nobody will see.

### How a session ends

[ending.rs](../crates/farpane-session/src/ending.rs) sorts every error into a cause that the window can explain, and says whether trying again makes sense.

- `Decided`: the Mac or someone at it ended the session. A refused sign-in and an orderly close count the same (`by_mac`). Never tried again.
- `Lost`: the video stopped after it had worked, while the connection still lives. The network may recover, so it is tried again.
- An error of the network itself is tried again too, unless the proof was sent and the session never opened.
- `ModeFault`: Smooth did not work, with the reason. Auto uses it to choose Standard.

## Pictures over TCP

The reader and the decoder are two threads for one reason: **the Mac does not read while it is stuck sending.** If Farpane stopped reading because it was busy decoding, a key press would wait in the Mac's network buffer. So the reader always reads, and the queue between the two takes up the difference.

### Pausing the Mac

A queue only moves the problem if the decoder is slow for long. Then the Mac is asked to stop pushing:

- Pause when the oldest update that waits has waited more than 100 ms, for at least 250 ms.
- Go on when that is below 30 ms, and ask for one whole picture.

Two details matter. What waits behind a requested whole picture does not count until that picture is decoded, or each pause would cause the next one. And the update that is being decoded does not count, or a large one would look like a backlog.

Pushing also stops while the window is minimized.

### From rectangles to a finished picture

The Mac does not say where one picture ends. It sends updates that go down the screen in bands. If a paint happened in between, the upper half would be new and the lower half old.

[Screen](../crates/farpane-session/src/screen.rs) therefore has two buffers. The decoder paints into the back one. A picture is finished when the next update starts higher on the screen than the last, or when updates pause for a moment, and then the changed areas are copied to the front one.

- The pause is 3 ms. If bands of one picture were seen to pause longer, it grows up to 8 ms.
- Nothing is held for more than 33 ms, so a slow link still shows progress. A picture of a new size is the exception: the old one stays until the new one is complete, for at most 2 seconds.
- Time that an update needs to arrive or to be decoded is no pause.

The drawing thread takes the front buffer with the list of changed areas. It holds the lock while it uploads them. Measurements showed that the decoder then waits 0.4 to 3 ms, which is less than a third buffer would cost in memory and copying ([TESTING.md](TESTING.md)).

## Video and sound over UDP

```mermaid
flowchart LR
    U[UDP socket<br>shared by port] --> Q1[8,192 packets]
    Q1 --> V[Receiving<br>decrypt, reorder, join]
    V --> Q2[60 pictures<br>or 32 strips]
    Q2 --> X[Decoding<br>FFmpeg]
    X --> Scr[Screen]
    V -- "reports, requests" --> U
    U --> Q3[Sound packets] --> A[Sound<br>decode] --> J[Reserve<br>60 to 240 ms] --> L[Speaker]
```

### Sockets

The Mac names its ports, normally 5900 to 5902, and it sends to **the same port numbers on this computer**. That leads to some rules in [udp.rs](../crates/farpane-session/src/udp.rs):

- **One socket for each local address and port, shared by all sessions.** Two Macs need the same local ports at once. Windows allows two sockets on one port, but gives every packet to the first. So there is one socket, and packets are sorted by the address they come from. One that belongs to no session is dropped.
- **Send first.** The receiving threads start before the offer goes out, and each sends a report from its port at once. A firewall then takes the Mac's packets for answers, and no rule or administrator is needed.
- **A large receive buffer.** One picture arrives as a burst. Farpane asks the system for 8 MiB.
- **No read timeout.** On Windows a packet that arrives just as the timeout ends can be lost. The socket does not block, and the thread sleeps for half a millisecond when there is nothing.

### From packets to pictures

Packets can arrive in another order. [Reorder](../crates/farpane-protocol/src/media/reorder.rs) waits 20 ms for a missing one, then goes on without it. The Mac never sends a packet twice, so waiting longer gains nothing.

[Pictures](../crates/farpane-protocol/src/media/pictures.rs) joins the payloads into one compressed picture. The end of a picture is marked. If the time stamp changes without the mark, the picture was cut. After any loss nothing is handed out before a repair arrives, since every picture is built on earlier ones, and a missing one would leave wrong text on the screen for as long as nothing there changes.

There are two repairs:

| Repair | What it is | When Farpane uses it |
| --- | --- | --- |
| Refresh | A picture built only from one that Farpane has acknowledged. Small | First, for whole pictures |
| Keyframe | A picture that needs no other. Large | If no refresh came within 1.5 seconds, always for strips, and after a change of the decoder |

A first keyframe without the decoder's settings (VPS, SPS and PPS) counts as lost. They can be in the very first packet, and its loss leaves no gap in the numbers that anybody could see.

### Strips

Four strips are four streams with neighboring sender numbers, but only one decoder: each strip can refer to the others. Every packet carries a number that gives the decoding order across all four ([strips.rs](../crates/farpane-protocol/src/media/strips.rs)).

The Mac leaves out strips that did not change. Within a frame the numbers go up by one, and only if the last strip is left out is its number skipped. A number that is missing anywhere else is a loss.

This leaves one case that looks the same both ways: the whole last strip was lost. [References](../crates/farpane-protocol/src/media/references.rs) settles it. It reads from each picture's header which earlier ones it is built from. If a later picture needs the missing one, it was a loss, and that picture is never shown. If no later picture needs it, the last strip can stay out of date until it changes again. This is a known limit ([BACKLOG.md](BACKLOG.md)).

For strips Farpane asks for a keyframe and not a refresh, as the Mac then sends pictures that need ones it never sent. The keyframe comes within about 25 ms.

### A decoder that is too slow

- With whole pictures on NVIDIA, Intel or VA-API, up to three that wait are decoded together, and only the newest is copied from the card. Each is still decoded, as the next needs it.
- NVIDIA's decoder takes four strips at a time.
- If the queue is full, which for strips is after about 70 ms, Farpane passes over all that waits and starts again from a keyframe. The picture then stops for a moment and is never wrong.

### Slow networks

[limit.rs](../crates/farpane-session/src/limit.rs) keeps the Mac from sending more than the network carries. By itself the Mac goes down to about 20 Mbit/s and no further.

A second is bad if packets queued for more than 200 ms or more than 5% were lost, near that rate. After two bad seconds Farpane makes a new offer with a lower limit: 80% of what arrived, and at least 3 Mbit/s. After 15 calm seconds it tries one and a half times as much. If that was too much, it goes back and waits twice as long before the next try, up to 4 minutes.

How long packets queue is not measured with a clock that both sides share, as there is none. `RateReports` compares how the delay changes over a short and over a long time. The amount by which the short-term delay is longer is taken as the queue.

A new offer keeps the ports and costs a pause of 0.25 to 0.35 seconds.

### Sound

The Mac sends AAC-ELD at 48 kHz in units of 10 ms. The sound thread decodes them, and [playback.rs](../crates/farpane-media/src/playback.rs) keeps a reserve so that a late packet is not heard.

- It starts with 60 ms. Each time it runs dry, it grows by 40 ms, up to 240 ms, and it shrinks again while the network behaves.
- A gap of up to 10 units is filled with a faded mirror of what was heard last, then silence. Hard cuts can be heard as clicks, so each edge fades over 5 ms.
- The Mac's clock and the sound card's clock never run equally fast. Every 10 seconds, reserve that was not needed is cut out at the place where the two ends fit best.
- If the output device disappears, the player opens the new one after a second. The session does not notice.

Sound can fail on its own. The video goes on, and the window says why there is no sound.

## Decoding

[ffmpeg.rs](../crates/farpane-media/src/ffmpeg.rs) loads three FFmpeg libraries when Smooth or sound first needs them: `avutil`, `swresample` and `avcodec`. A release build looks only in the folder `ffmpeg` beside the program. They stay loaded until the program ends, because each reload left 18 handles open.

There are no generated bindings. The code declares the few functions it needs and the first part of the structures that it reads. A library of another major version is not loaded. One field is also written, so its position is compared with FFmpeg's own option table first. If it is elsewhere, the routes that need it are switched off. `crates/farpane-media/layout/offsets.c` prints the positions for a new version.

### Routes

| `Route` | FFmpeg decoder | Colors | Where |
| --- | --- | --- | --- |
| `Nvidia` | `hevc_cuvid` | 4:4:4 and 4:2:0 | Windows and Linux |
| `Intel` | `hevc_qsv` | 4:4:4 and 4:2:0 | Windows |
| `D3D11` | `hevc` with Direct3D 11 | 4:2:0 | Windows, meant for AMD |
| `Vaapi` | `hevc` with VA-API | 4:2:0, and 4:4:4 where the driver has it | Linux, Intel and AMD |
| `Software` | `hevc` on four threads | 4:4:4 and 4:2:0 | Everywhere |

`Plan::new` decides before a session: the decoder that the user chose if it works, else the first one that decodes 4:4:4, else the first one for 4:2:0, else software. "Works" is not a question to the driver. Each route decodes a small picture of each kind that is built into the program, and a picture with that kind of color has to come out. The answers are kept until a decoder fails in a session.

If a decoder fails while it runs, the next route takes over. It has seen none of the earlier pictures, so it needs a keyframe with all settings, and Farpane asks for one at once. A still screen would send nothing that could show the need.

FFmpeg falls back to software without a word. For VA-API a callback therefore refuses every format that is not on the card.

### From the card to memory

Every route ends with a `VideoFrame`: three planes of 8-bit samples in ordinary memory. Decoded pictures are copied from the card, and the drawing uploads them again. Keeping them on the card would save about 2 ms for each picture, only where one NVIDIA card does both, and would tie the decoder to the renderer.

FFmpeg may leave space after each row that nobody has written. `planes` gives such memory as `MaybeUninit`, and `rows` gives safe slices of the part that was written.

Decoders on a card keep a picture until the next one arrives, which would add a frame of delay. Farpane puts two empty markers (`NEXT_PICTURE`) behind each picture, so that it comes out at once. The software decoder works on four pictures at a time and holds three back. If nothing new came for 30 ms, they are pushed out.

## Drawing

### One transform for painting and pointing

[View](../crates/farpane-canvas/src/view.rs) holds the size of the picture, where it starts in the window and its scale, in physical pixels. The renderer uses it to place the picture, and the pointer uses the same value to find the pixel under it. If the two were computed apart, a click would miss as soon as one of them rounds differently.

If the picture is up to 2 pixels smaller than the window, it is drawn at its actual size and not stretched. A stretch by a fraction of a percent would blur all text.

### Windows: a layer beneath the controls

GPUI 0.3.0 has no way to show video on Windows, and its [embedding of native views](https://github.com/zed-industries/gpui/blob/main/crates/gpui/src/window/native_view.rs) works only on macOS. Giving it each picture as an image works, but takes 4 to 9 times the processor time.

Windows composes a window from layers (DirectComposition). GPUI draws on one. [layer.rs](../crates/farpane-canvas/src/layer.rs) puts a second one beneath it, with its own Direct3D device and its own thread. The window's background is transparent, so the Mac shows wherever GPUI draws nothing, and the bar and the notices lie on top.

This needs one changed line in GPUI: it has to use the upper of the two places that a window offers. That is why the repository has a copy of its renderer ([Upgrading GPUI](#upgrading-gpui)).

- Only changed areas are uploaded, or changed strips.
- The colors of the video are computed in the shader: full-range BT.709, then from Display P3 to sRGB.
- The layer says that it has transparency although it has none. Windows then always composes it. Otherwise G-Sync takes the picture for a game, and the monitor's refresh rate jumps and flickers.
- The drawing waits until Windows wants a new frame, with at most one in advance. This keeps the delay low without tearing.

If drawing fails, for example because the graphics driver restarted, the layer is made again once. If that fails too, Standard and Exact go on with tiles. Smooth ends with a reason and offers Standard, as tiles on Windows do not take video.

### Linux: tiles

On Linux every mode is drawn as GPUI images of 1024 × 1024 pixels ([tiles.rs](../crates/farpane-canvas/src/tiles.rs)). Only tiles that touch a changed area are made again. Smaller tiles would share a texture, and GPUI would then blend a neighbor into the edges.

Video is turned into sRGB on the processor ([video.rs](../crates/farpane-canvas/src/video.rs)), with up to four threads and the same math as in the shader. This happens in two steps. `take` only copies the planes, because the decoder has to wait meanwhile. `draw` does the slow part afterwards.

If the window shows the picture at half its size or less, it is made at half its size, where each pixel is the mean of four. Nobody could see the difference, and only a quarter as much has to be cut and uploaded. [TESTING.md](TESTING.md) has what this reaches. A layer of its own on Linux is still a candidate for larger pictures (L3 in [BACKLOG.md](BACKLOG.md)).

### Never through GPUI's state

A picture never goes through a GPUI entity. The drawing thread reads `Screen` itself. Only the tiles go to the window, through a channel with room for one, so that a slow window slows the drawing and not the decoder.

## Changing and replacing sessions

A session cannot change its quality or its monitor. Farpane opens a new one in the same window. How this happens is decided in one place without a clock, a thread or a window: [lifecycle.rs](../crates/farpane/src/desktop/lifecycle.rs). It takes events and the time as arguments and returns what to do. `Desktop` does it. So each order of events can be tested as a plain function call.

```mermaid
stateDiagram-v2
    [*] --> Connected
    Connected --> Changing: the user changes quality or monitor
    Changing --> Connected: the new session opened, or the old one stays
    Connected --> Retrying: the network failed
    Changing --> Retrying: failed, and no old session is left
    Retrying --> Changing: time is up, or "Retry now"
    Retrying --> Ended: cancelled
    Changing --> Ended: failed for good
    Connected --> Ended: ended by the Mac, or for good
    Ended --> Changing: the user tries again
```

### How Auto chooses

A Mac is set to Auto or to one fixed quality. [auto.rs](../crates/farpane/src/auto.rs) makes the choice from three facts: whether the user wants a virtual screen, whether another monitor than the main one is shown, and whether this computer can decode Smooth. It is a plain function of these, so every combination is tested.

- **First** it takes Smooth, unless this computer cannot decode it or another monitor is chosen, as the Mac sends only the main one in Smooth. Then it takes Standard.
- **After a failure** of Smooth it goes to Standard once and says why. The session reports one of four causes (`Fault`): no video came over UDP, the Mac did not send it, another viewer holds it, or this computer could not decode it.
- **It asks first** if the move would drop a virtual screen. Everybody at the Mac would suddenly see its real monitors.
- **It never picks Exact.** That is for people who need each pixel and accept slower motion.

### Never without a viewer

A Mac that was locked when its viewer came locks itself when the last viewer leaves. So a change must not leave it alone, not even for a second.

| Case | What Farpane does |
| --- | --- |
| The usual one | Opens the new session while the old one still runs, then closes the old one |
| From Smooth to Smooth | The Mac gives Smooth to one viewer at a time. A **holding connection** without picture and without control joins, then the old session ends, then the new one opens |
| After a virtual screen | The same, with 5 seconds in between for the Mac's monitors to come back |

The holding connection is made again up to three times if the network loses it. If somebody at the Mac ends it, the change is given up. A person who ended the session does not want the next one.

### Taking a change back

If the new session does not open and the old one still runs, the old one stays. `Kept` remembers the settings from before, and `Kept::undo` restores only what such a change sets: the quality and whether Auto chose it, the monitor, the virtual screen and its size, and view only if the change was about that. Whatever else the user did meanwhile stays.

### Trying again

After a lost connection Farpane tries after 1, 2, 4, 8 and 15 seconds. A try is used up even if it opened a connection, and all five come back once a connection has lasted a minute. A Mac that accepts and fails each time is therefore not tried forever.

An automatic try never asks the person at the Mac again, and it never repeats a sign-in that was refused.

### Leaving while it reconnects

The user can close the window while no session is open. If the Mac is to be locked at the end, nobody could do that then. So the window stays, connects once more at once, locks the Mac and closes (`Leaves::Later`). Closing it a second time leaves without that, and the user is told that the Mac may not be locked.

### When input is allowed

`takes_input` is true only if all of this holds: the session is connected, its first picture was really drawn, the user may control and did not choose view only, the Mac is not silent, and its screen is not just changing size. A click before the first new picture would go to something that the user does not see.

This is checked in the window, and **view only is checked in the session as well**. The Mac takes input even from a viewer that asked only to watch, so one check in the window would not be enough.

## Input

### Keys and text

Shortcuts and typing go two ways:

- A key together with Ctrl, Alt or the Windows key, and keys such as the arrows, go as keys. If the Mac's preset says so, Ctrl becomes Command together with C, X, V, A, Z, Y, F or S, as long as neither Alt nor the Windows key is down. Ctrl+Y goes as Command+Shift+Z. Other keys keep Ctrl, and a switch for terminals keeps it for all. Because Ctrl may turn into Command, it is not sent alone when it goes down.
- Text comes from GPUI's text input, finished: with dead keys, AltGr and input methods applied. It goes as characters. So an é is sent once, however it was typed.

`Hands` ([input.rs](../crates/farpane-session/src/input.rs)) knows which keys and buttons the Mac believes to be down. `Input::ReleaseAll` lets all of them go. It is sent when the window loses the focus, when a session is replaced, when view only starts and when the Mac falls silent.

### Pointer and wheel

A position in the window becomes a pixel on the Mac through `View`. In Standard and Exact the Mac may send a smaller picture, but positions always count in full pixels.

A mouse wheel turns in lines and a touchpad in pixels. They are different inputs (`Input::Wheel` and `Input::Glide`) with settings of their own. A touchpad's movement has a beginning and an end, which the Mac needs for its own momentum.

### The desktop's own keys

Alt+Tab and the Windows key normally never reach a program.

**Windows** ([windows_keys.rs](../crates/farpane/src/windows_keys.rs)). A low-level hook runs on a thread of its own while the Mac's window is active. It takes only the Windows key and Alt+Tab, and only while the Mac takes input. Windows has to see a key go down and up, or neither, so a key that was taken when it went down is taken when it goes up, whatever has changed meanwhile. The hook reads only atomic values, the active window and the state of a few keys, and waits for none of them. Windows removes a hook that is slow.

**Wayland** ([grab.rs](../crates/farpane/src/desktop/grab.rs)). A program cannot take keys. It can ask the desktop to leave its shortcuts to one window. The desktop may refuse, or take them back at any time, and Farpane shows which it is. The request goes over GPUI's own connection to the display, which [wayland.rs](../crates/farpane/src/wayland.rs) borrows with an event queue of its own.

**X11** has no such request, so the keys stay with the desktop. **Press on the Mac** in the panel works everywhere.

## Clipboard

The rules are in [rule 7](SPEC.md#rule-7-view-only-clipboard-and-files). [clipboard.rs](../crates/farpane/src/desktop/clipboard.rs) carries them out, and the parts that differ between systems are behind the trait `System`.

### Keeping the order

Reading this computer's clipboard can take time, since another program may hold it. If a user copies and pastes quickly, the shortcut could reach the Mac before the text, and the Mac would paste something older. If Return follows, the wrong text is sent to somebody.

```mermaid
sequenceDiagram
    participant U as User
    participant W as Window
    participant C as Clipboard
    participant S as Session
    U->>C: copies
    W->>C: starts to read
    U->>W: Ctrl+V, then Return
    Note over W: Both wait behind the read
    C-->>W: text
    W->>S: text
    W->>S: Ctrl+V, Return
```

- The waiting paste holds back all input after it, for at most 1 second.
- If the read fails, takes too long, or finds that the clipboard has changed meanwhile, the paste and everything behind it are dropped, and the user is told. Dropping only the paste would send the Return alone.
- A copy that cannot go, because it is too large or marked as secret, stops one paste. The next one pastes what the Mac has.

Such a message ends with the next paste. It carries what it is about (`About::Paste`), so its wording can change freely.

### Numbers against late answers

Windows counts every change of the clipboard. On Linux `counted.rs` makes such a number from the content. A read remembers the number, and a **generation** that goes up whenever sharing starts over: with view only, a new session, a silent Mac or a changed setting. A result counts only if both are still the same.

In the other direction, the Mac's text is written only if the clipboard here has not changed since the Mac's did. The user's own newer copy wins.

What Farpane itself puts on the clipboard has a mark, so no window sends it on. If Windows does not take the mark, the clipboard is emptied. Otherwise text from one Mac could travel to another.

### One archive for everything

The Mac sends its whole clipboard in one compressed archive, with all formats of the copied item. Two words of text can come with megabytes of pictures. [pasteboard.rs](../crates/farpane-protocol/src/pasteboard.rs) reads it as a stream, keeps the text or one picture, and skips the rest. It reads to the end even if it has what it wants, because the mark for a secret copy can stand behind it.

## Files

Dragging files onto the picture starts a drag on the Mac, so its folders open and light up under the pointer. After the drop the Mac says which folder it was, and the copy begins. The copy protocol has numbers for each copy and carries names, sizes, dates and data.

- **A thread for each drop or download** waits for the disk. The owner sends the parts, so files share the one connection with input. At most about 64 KiB waits for the owner and up to 128 KiB in the socket, so a key never waits behind more than that.
- **At most four at once.** With 143 files at once, the Mac's own copy service crashed and took the session with it.
- **Names are not trusted.** `safe_name` removes what could leave the folder or what Windows cannot store. A file is written into a folder of its own, checked against the size that the Mac announced, and moved into place under a name that is free.
- **The offer has to belong to the gesture.** The Mac uses the same number for every drag. Farpane takes paths only if they were announced while the button was held. If an earlier drag could still own them, the user has to look at the paths and confirm.

[files.rs](../crates/farpane/src/desktop/files.rs) in the program shows the progress and asks before a change or a close would cut a copy.

## Settings and passwords

### The settings folder

All that Farpane keeps is below one folder. [SPEC.md](SPEC.md#folders) lists the files. [folders.rs](../crates/farpane/src/folders.rs) knows the paths and deletes old files only by their exact names.

### The settings file

`macs.json` has a version, the settings of this computer (look, decoder, updates), the list `toForget` and the list of Macs. [macs.rs](../crates/farpane/src/macs.rs) reads and writes it.

**Reading** is careful in the direction of keeping data:

| What is found | What happens |
| --- | --- |
| No file | An empty list |
| A file that cannot be opened | `Closed::Unread`: nothing is saved in this run |
| A newer version than this program knows | `Closed::Newer`: shown, never written |
| Text that is no valid JSON | It is copied to `macs.damaged.json`, and the list starts empty. If that copy fails, nothing is saved |
| One Mac that cannot be read | The others are used. The whole file is copied to `macs.damaged.json` first. If that copy fails, nothing is saved |

If the file is closed, the password store is left alone too. Otherwise Farpane could delete the password of a Mac that it merely failed to read.

A new field needs a default that means "as before", since files without it exist.

**Writing** replaces the file as a whole: a new file, a flush to the drive, then a rename. Without the flush, a file system may do the rename before it has written the bytes, and a power cut in between would leave an empty list. The copy in `macs.damaged.json` is flushed too, as the next save leaves out what only that copy still has. `Running` counts changes. `changes` goes up with each one, and `saved` follows only after a write that worked. So a timer that ran out can never make data count as saved. Changes within half a second are written together.

### Passwords

A password is in Windows Credential Manager or in the Secret Service (GNOME Keyring, KWallet) and never in a file. [vault.rs](../crates/farpane/src/vault.rs) puts the address and the user in front of the password, inside the secret. A password that was kept for one address can therefore never be sent to another, even if the settings file is edited by hand.

The entry has a name made of a namespace and the ID of the Mac. The namespace is `Farpane`, `Farpane portable` or `Farpane in <folder>`, so a test folder never finds a real password. **These names must never change**, or every user has to type every password again.

All calls run on one thread, in the order in which they were asked for. The Secret Service may show a window and wait for the user to unlock the keyring, which can take half a minute.

### Two stores without a transaction

The settings file and the password store can each fail, and Farpane can be killed between them. [passwords.rs](../crates/farpane/src/running/passwords.rs) keeps an order that is safe to break off at any point:

| What happens | Order | If it stops in the middle |
| --- | --- | --- |
| A new Mac with a password | Save the Mac, then the password | A Mac without a password. The user types it again |
| The Mac accepted another password | Replace it at once, even if the file cannot be written | Never the old one again |
| Forget a password | Write the ID to `toForget`, delete, remove the ID | The next start deletes it. Until then it is not used |
| A new password while a deletion is open | Write the new one, then remove the ID | The user types it once more. The old one is never used |

`toForget` holds only IDs. A password whose ID is there is never read, whatever else is set.

## Finding and checking Macs

- **[nearby.rs](../crates/farpane/src/nearby.rs)** collects what the network says about `_rfb._tcp`. On Windows it asks the system's DNS-SD ([bonjour.rs](../crates/farpane/src/nearby/bonjour.rs)), on Linux Avahi ([avahi.rs](../crates/farpane/src/nearby/avahi.rs)). [tailscale.rs](../crates/farpane/src/nearby/tailscale.rs) runs `tailscale status --json` once when the user asks. All of them only fill in an address. None can sign in or save.
- **[mdns.rs](../crates/farpane-session/src/mdns.rs)** looks up names such as `studio.local` on Windows, on every network adapter at once. Windows' own lookup waits for each adapter and took 15 seconds on a computer with virtual ones.
- **[check.rs](../crates/farpane-session/src/check.rs)** looks up a name, connects and reads the greeting. It has a type that can only read, so it cannot send anything, least of all a password.
- **[connection_link.rs](../crates/farpane/src/connection_link.rs)** and **[portable.rs](../crates/farpane/src/portable.rs)** read links and files with a Mac. Both accept exactly what is defined and refuse the rest. A link only makes a proposal in the window. It cannot connect, look anything up or load a password.

`address::open` is the one place where a connection to a Mac is opened. With `FARPANE_ONLY_HERE=1` it refuses everything that is not this computer.

## Updates

A build knows its feed only if `FARPANE_UPDATE_FEED` was set when it was built. Without it there is no updater, and the button opens the release page.

```mermaid
flowchart LR
    A[Ask the feed<br>10 s after the start, then daily] --> B{Newer?}
    B -- yes --> C[Tell the user]
    C -- "click" --> D[Download, check size and SHA-256]
    D --> E[Ready]
    E -- "click" --> F{Anything open<br>or unsaved?}
    F -- no --> G[Check the file again, install]
```

- [updates.rs](../crates/farpane/src/running/updates.rs) in `Running` decides when, as only `Running` knows whether a Mac is open. [update.rs](../crates/farpane/src/update.rs) does the network and the checks on a thread of its own.
- **Nothing open** is asked three times: at the click, after the file was checked again, and after the installer has started. A user can open a Mac in each of these moments.
- **On Windows** [update/windows.rs](../crates/farpane/src/update/windows.rs) starts the installer and waits until it says that it runs, by a file. Only then Farpane ends. If Windows blocks the installer, Farpane stays as it was. The downloaded file stays open meanwhile, so nobody can exchange it.
- **On Linux** [update/linux.rs](../crates/farpane/src/update/linux.rs) puts the new AppImage in the place of the old one with one rename. The folder for the download belongs to the user alone. `main` starts the new one as the very last step.
- A copy from the portable zip, the .deb, the .rpm or the .flatpak does not update itself.

What the feed says of a file is signed, and `read_feed` offers nothing without that ([SPEC.md](SPEC.md#updates)). The public key is in `update/key.txt`, which the release scripts read too. `ring` checks the signature, as it is there for HTTPS already.

## Log, statistics and diagnostics

The log ([logbook.rs](../crates/farpane/src/logbook.rs)) has one file for each day. Each line is written at once, so that a crash inside a graphics driver still leaves the last step.

**Names stay out in two layers.** Code that learns an address or a name registers it with `address::hide`, and each line of the log goes through `address::hidden`, which puts `<Mac 1>` in its place. When the user exports [diagnostics](../crates/farpane/src/diagnostics.rs), the text is cleaned once more with everything in the settings. What a user types or copies has no such net, as nobody can say in advance what it will be. So the types that carry it cannot print it: `Input`, `Text`, `Picture`, `Png` and `Received` give only the kind or the size in `Debug`. `Found`, which holds what was read from this computer's clipboard, and `Mac`, with its name, address and user, have `Debug` in the tests only, so a log line with one of them does not compile. Smaller types with an address or a name, such as `Address` and `Candidate`, still print it. The two layers replace those that are saved or connected to. No log line uses such a type for any other, and none may.

`Meter` counts pictures, bytes and waiting times without looking at any content. [overlay.rs](../crates/farpane/src/overlay.rs) shows it twice a second and writes the rest to a file while the statistics are open.

Diagnostics report what was planned and what really happened as separate facts: the decoder that was chosen, the one that decodes, the layer or tiles that draw. One value for both would hide a fallback.

## Windows and Linux

One program for each system comes from the same source. Windows, sessions, decisions and settings are the same code. What talks to the system is in a small file beside its user, and where one system has nothing to offer, a file with the same functions does nothing.

There is no large platform trait. It would have to describe dialogs, clipboards, folders and hooks in one place, and each change would touch everything. A small trait exists only where a test has to put something else in its place, such as `Keeper` for passwords and `System` for the clipboard.

| Subject | Windows | Linux |
| --- | --- | --- |
| Settings folder | [windows_folders.rs](../crates/farpane/src/windows_folders.rs): `%LOCALAPPDATA%\Farpane`, or the folder of its package for the copy from the Microsoft Store | [linux_folders.rs](../crates/farpane/src/linux_folders.rs): `$XDG_DATA_HOME/farpane` |
| One Farpane for each folder | [instance/windows.rs](../crates/farpane/src/instance/windows.rs): named pipe, and a mutex for the installer | [instance/unix.rs](../crates/farpane/src/instance/unix.rs): lock and socket |
| Passwords | [credential_manager.rs](../crates/farpane/src/vault/credential_manager.rs) | [secret_service.rs](../crates/farpane/src/vault/secret_service.rs) over D-Bus |
| Drawing | [desktop/layer.rs](../crates/farpane/src/desktop/layer.rs): Direct3D layer | [desktop/no_layer.rs](../crates/farpane/src/desktop/no_layer.rs): tiles |
| Decoding on a card | NVIDIA, Intel, Direct3D 11 | NVIDIA, VA-API |
| Sound | [speaker.rs](../crates/farpane-media/src/speaker.rs): WASAPI | [linux_speaker.rs](../crates/farpane-media/src/linux_speaker.rs): ALSA's library, which PipeWire and PulseAudio serve |
| Clipboard | [clipboard/native.rs](../crates/farpane/src/desktop/clipboard/native.rs) | [clipboard/linux_native.rs](../crates/farpane/src/desktop/clipboard/linux_native.rs) and `counted.rs`, through GPUI |
| The desktop's own keys | [windows_keys.rs](../crates/farpane/src/windows_keys.rs): hook | [desktop/grab.rs](../crates/farpane/src/desktop/grab.rs): request on Wayland |
| The Mac's pointer shape | [desktop/cursor.rs](../crates/farpane/src/desktop/cursor.rs) | [desktop/no_cursor.rs](../crates/farpane/src/desktop/no_cursor.rs): the usual arrow |
| Taskbar list | [jump_list.rs](../crates/farpane/src/jump_list.rs) | [no_jump_list.rs](../crates/farpane/src/no_jump_list.rs) |
| Staying awake | [awake/windows.rs](../crates/farpane/src/desktop/awake/windows.rs) | [awake/screen_saver.rs](../crates/farpane/src/desktop/awake/screen_saver.rs) over D-Bus |
| A message without a window | [message_box.rs](../crates/farpane/src/message_box.rs) | [message_box/notification.rs](../crates/farpane/src/message_box/notification.rs) |
| Finding Macs | [nearby/bonjour.rs](../crates/farpane/src/nearby/bonjour.rs) | [nearby/avahi.rs](../crates/farpane/src/nearby/avahi.rs) |
| Updating | [update/windows.rs](../crates/farpane/src/update/windows.rs) | [update/linux.rs](../crates/farpane/src/update/linux.rs), AppImage only |
| Choice of display | | [displays.rs](../crates/farpane/src/displays.rs) |

Checks for the operating system must not enter `farpane-protocol`, the trust rules or `Lifecycle`. If a system cannot do something, the interface says so, and the session does not behave differently.

**Three things about Windows** that explain odd lines in the code:

- Window callbacks are registered only through [subclass.rs](../crates/farpane/src/subclass.rs). Messages can be nested, and a window can end while one of its callbacks runs.
- Farpane exports `RTSSHooksCompatibility` with the value 0. RivaTuner Statistics Server, which comes with MSI Afterburner, rewrites Windows' graphics functions in every program. With two drawing threads that crashed. It looks for this name and then stays out.
- `IntelControlLib.dll` is kept loaded until the end, as a thread of the driver was seen to run after the library was unloaded.

**Two about Linux:**

- A Wayland desktop ends the whole connection if a program asks for the same thing twice. Each Mac's window therefore keeps its own request for the keys.
- GPUI can close the display before it drops its views. So nothing that was borrowed from it is freed in a destructor.

## Unsafe code

Farpane calls Windows, graphics drivers, FFmpeg and ALSA directly. They exchange pointers, handles and callbacks, and Rust cannot check how long a callback runs, how many bytes a driver reads or who frees a picture. In an `unsafe` block Farpane takes that responsibility itself.

**The rest stays safe.** `farpane-protocol`, `fake-mac` and `farpane-probe` have `#![forbid(unsafe_code)]`. The other crates have `#![deny(unsafe_code)]`, and only the files in the table are exempt with `#[allow(unsafe_code)]`. A caller of these files passes ordinary Rust values and needs to know nothing about the rules inside.

### Inventory

The program's own source has **162** `unsafe { ... }` blocks. The number changes with the code, and this table with it.

| Area | Blocks | What the code has to guarantee |
| --- | ---: | --- |
| [FFmpeg and graphics cards](../crates/farpane-media/src/ffmpeg.rs) | 32 | Functions and structures match the loaded libraries. Pointers, sizes and formats of planes are valid while they are borrowed. Each reference has one owner |
| [Direct3D layer](../crates/farpane-canvas/src/layer.rs) | 14 | Uploads stay inside source and target. Only the drawing thread uses the device context |
| [Windows clipboard](../crates/farpane/src/desktop/clipboard/native.rs) | 25 | Opened and closed on one thread. Memory of another program is `MaybeUninit`, and only what the format defines is read. Windows owns a block only after a write that worked |
| [Pointer shape](../crates/farpane/src/desktop/cursor.rs) | 9 | Buffers match the size of the bitmap. A pointer stays valid until Windows no longer uses it |
| [Bonjour](../crates/farpane/src/nearby/bonjour.rs) | 12 | Windows gets a number as context and never a pointer. Names and requests are freed only after the last callback. No panic crosses into Windows |
| [Keyboard hook](../crates/farpane/src/windows_keys.rs) | 10 | Event pointers are read only for the right messages and only during the callback. No panic crosses into Windows |
| [Linux sound](../crates/farpane-media/src/linux_speaker.rs) | 12 | Signatures match ALSA's headers. The device is used and closed on the thread that opened it. Buffers hold as many frames as are named |
| [Windows sound](../crates/farpane-media/src/speaker.rs) | 7 | COM lives as long as its thread needs it. Each buffer is given back before the next. The thread's priority is given back on the same thread |
| [One Farpane for each folder](../crates/farpane/src/instance/windows.rs) | 6 | The pipe has one owner. The mutex stays open until the program ends |
| [Window callbacks](../crates/farpane/src/subclass.rs) | 4 | The state stays alive while Windows may call, also in nested messages and after a removal that failed |
| [Taskbar list](../crates/farpane/src/jump_list.rs) | 4 | COM is started on the thread that uses it. Strings live until Windows has copied them |
| [Log](../crates/farpane/src/logbook.rs) and [clock](../crates/farpane/src/clock.rs) | 7 | A crash record is read only while Windows provides it. Writing the crash line takes no memory |
| [Credential Manager](../crates/farpane/src/vault/credential_manager.rs) | 3 | Strings and secrets outlive the call. Copies are cleared, and what Windows gave is freed with its own function |
| [Wayland](../crates/farpane/src/wayland.rs) | 2 | Display and surface are borrowed only from a live window. They are never closed here |
| [Always on top](../crates/farpane/src/desktop/on_top.rs) | 2 | Only handles and numbers go in |
| [Windows' folders](../crates/farpane/src/windows_folders.rs) | 3 | A path is copied before its string is freed. COM is ended only if this call started it. The name of a package is given the room that Windows documents |
| [Message box](../crates/farpane/src/message_box.rs) | 1 | Both texts outlive the call, which waits for the user |
| [Memory pools on Linux](../crates/farpane/src/linux_memory.rs) | 1 | Set before another thread starts |
| [Moving files](../crates/farpane/src/move_file.rs) | 1 | Both paths end with a zero and outlive the call |
| [Round trip](../crates/farpane-session/src/session.rs), [room to send](../crates/farpane-session/src/connect.rs), [staying awake](../crates/farpane/src/desktop/awake/windows.rs), [version of Windows](../crates/farpane/src/diagnostics.rs) | 7 | Sockets, handles and buffers are valid during the call. A field is read only if the system filled it |

There are 8 more blocks in tests, 11 in examples and 61 in the copy of [GPUI's renderer](../vendor/gpui_renderer_d3d11), which makes **242** in the repository. The count leaves out dependencies, `unsafe` functions and traits, and attributes such as `#[unsafe(no_mangle)]`. Putting several calls into one block makes the number smaller and the review harder.

### Three places that need the most care

- **A picture that changes threads.** `Frame` in `ffmpeg.rs` has a manual `unsafe impl Send`. It relies on two facts: the decoder does not write to a picture that it has handed out, and FFmpeg may free it on another thread. It is not `Sync`. Both facts have to be looked at again before pictures are shared or stay on the card.
- **Rows with gaps.** The last byte that a plane needs is at `(rows - 1) * pitch + row_bytes`. This must not overflow, and each row must fit into its pitch. [FFmpeg can leave space between rows](https://ffmpeg.org/doxygen/trunk/structAVFrame.html), and a Rust slice over memory that nobody has written is undefined behavior.
- **Priority of the sound thread.** Windows wants it [given back on the same thread](https://learn.microsoft.com/en-us/windows/win32/api/avrt/nf-avrt-avrevertmmthreadcharacteristics). The guard `Ahead` cannot be sent to another one.

### Adding or changing unsafe code

1. Look for a safe function or an adapter that exists.
2. Keep the block to one call. Decisions, parsing and retries stay outside.
3. Say in a `// SAFETY:` comment how the code makes sure that the call's conditions hold. If the caller has to do that, put it into the type, or make the function `unsafe` and write a `# Safety` section.
4. Try wrong sizes, half-filled buffers, and an end in the middle.
5. Look at cleanup apart from memory safety. Safe Rust can keep memory for good too.
6. Update the table.

```sh
git grep -n -E 'unsafe[[:space:]]*\{' -- '*.rs'
cargo clippy --workspace --all-targets --locked -- -D warnings -D clippy::undocumented_unsafe_blocks
```

Clippy finds a missing explanation. Whether the explanation is true is for a person to check.

## Builds and releases

### FFmpeg

Farpane builds its own FFmpeg, as the usual builds have hundreds of parts that it does not use, and some are under the GPL. [installer/linux/ffmpeg.sh](../installer/linux/ffmpeg.sh) builds it for Linux in a Debian 13 container, and [installer/windows/ffmpeg.sh](../installer/windows/ffmpeg.sh) builds the Windows DLLs with a cross compiler. Both have only the decoders and the hardware routes in this document. The archives are checked against fixed sums. The source and the scripts go out with every release, as the LGPL asks.

### Packages

| File | Made by | Contents |
| --- | --- | --- |
| Windows installer | `installer/build.ps1`, `installer/farpane.iss` | The program, FFmpeg, licenses. For one user, without administrator rights |
| Portable zip | `installer/build.ps1` | The same with `portable.txt`, which makes Farpane keep its files beside itself |
| AppImage | `installer/linux/build.sh` | The program, FFmpeg, and copies of three keyboard libraries for systems that lack them |
| .deb, .rpm | `installer/linux/packages.sh` | The program and FFmpeg in `/usr/lib/farpane`. Everything else is asked for from the system |
| .flatpak | `installer/linux/flatpak.sh` | The .deb's files in a sandbox. Everything else is in the runtime that Flatpak fetches |

Graphics drivers and `libva` always come from the system, as they have to fit the card and the kernel. The Linux files are built on Debian 13, because a program needs at least the C library that it was built with.

[installer/licenses.ps1](../installer/licenses.ps1) lists the license of every linked crate, and the build stops if one is not on the list of accepted licenses.

### A release

[release.yml](../.github/workflows/release.yml) does all of it. In a private copy of the repository it makes no version and no draft. A run by hand then only builds the files, or makes a test build.

```mermaid
flowchart TD
    A[Commits on main] --> B[release-please keeps a pull request<br>with version and changelog]
    B -- merged --> C[Tag and draft]
    C --> D[Linux files are built,<br>installed and started]
    C --> E[Windows files are built and signed]
    D --> F[release.ps1: feed and SHA256SUMS,<br>into the draft]
    E --> F
    F --> G{check-release.ps1:<br>does everything fit?}
    G -- yes --> H[Published]
    G -- no --> I[The draft stays, for another run]
    H --> J[Website, winget, Microsoft Store]
```

The files of a release come from two machines, so nothing guarantees by itself that they belong together. The feed is what installed copies ask, and a wrong sum or signature there would make every one of them refuse the update.

- [try-packages.sh](../installer/linux/try-packages.sh) installs the .deb and the .flatpak on a bare Debian and the .rpm on a bare Fedora. It checks each FFmpeg library by name, and that Farpane loads its own and not one of the system. Then it opens a session in Standard and one in Smooth with the scripted Mac. Farpane also starts without FFmpeg, so a start alone would prove little.
- [build.ps1](../installer/build.ps1) runs twice for a release. With `-Compile` it compiles Farpane. Then [sign-in.ps1](../installer/sign-in.ps1) makes the certificate usable, and with `-Compiled` it packs, signs and looks at the signatures. So no crate's build script runs while files can be signed, and the step that signs in is the only one that gets the secrets.
- Each of the two builds sends its part of the feed along with its files. [release.ps1](../installer/release.ps1) compares version, address, size and sum of both with the files that arrived before it combines and signs them ([update-key.ps1](../installer/update-key.ps1)).
- [check-release.ps1](../installer/check-release.ps1) compares the draft as GitHub has it with the sums and the feed: each file, no more and no less. The workflow publishes with it. The button on GitHub's page would publish a draft that does not fit.
- [release-test.ps1](../installer/release-test.ps1) plays the whole thing through with small files and stand-ins, and replaces each file in turn to see that the check notices.

## How the design is tested

- **Protocol.** Functions from bytes to values, so tests give them cut, damaged and hostile bytes. The scripted Mac's half of SRP is checked against values from Apple's corecrypto, and the client's half against the scripted Mac.
- **Session.** `fake-mac` runs in the same process on a loopback address. It can refuse, stall, lose packets, close at a bad moment or send hostile archives.
- **Decisions.** `Lifecycle` and the retries take the time as an argument, so a test for a wait of 15 seconds takes none. `Auto`, the bitrate limit and the reserve of the sound use no clock at all: they work from facts, reports and counted samples.
- **Windows.** GPUI's test platform runs the real `Home`, `Desktop` and `Running` without a screen. A test can hold back an answer and give it later, to try both orders.
- **Storage.** Each step of a write can be made to fail, through the traits `Files` and `Keeper`.
- **Real Macs.** `farpane-probe` measures what a Mac does. A scripted Mac does what somebody believed a Mac does, so it can never settle such a question.

[TESTING.md](TESTING.md) has the results, and which tests suit which change.

## Upgrading GPUI

[vendor/gpui_renderer_d3d11](../vendor/gpui_renderer_d3d11) is the published crate `gpui_renderer_d3d11` 0.3.0 (SHA-256 `45d177a9bb51b2ce8ec40209b89bee463d9571e4cb6844546ee8455512e07447`, from GPUI's commit `531fd5df2f7fb9c6f8406f885c5254dfa5755ba9`). Apart from line ends and three files about its packaging, it differs in two places:

- `src/directx_renderer.rs` has `CreateTargetForHwnd(hwnd, true)` instead of `false`. GPUI then draws on the upper of the window's two places, and the lower one is free for the picture.
- `src/shaders.hlsl` has `dither_shadow` for soft shadows. Without it their steps show as rings.

At an upgrade, take the published crate of the new version, make both changes again and compare with `diff -r --strip-trailing-cr`. Then check on Windows, best with two monitors of different scaling. No Mac is needed:

| What | How | Right if |
| --- | --- | --- |
| Layer and clicks | `cargo run --release --locked -p farpane-canvas --example canvas-bench -- --check` | All eight lines say PASS |
| Tiles | The same with `--route image`, and Farpane with `--drawing tiles` in Standard with the scripted Mac | As above, and the session looks the same |
| Speed | The same with `--live --picture 1920x1080 --rate 30 --seconds 30` | The times are near those in [TESTING.md](TESTING.md) |
| Driver restart | A session with the scripted Mac, then Win+Ctrl+Shift+B | Picture and bar come back, and the log says "the layer starts over" |

On Linux, look again at three things that GPUI does not offer in this version: a surface for video (`Window::paint_surface` is for macOS only), a pointer of any shape, and a clipboard that does not wait.

## Where changes belong

| A change of | Goes to |
| --- | --- |
| A message, an encoding, a check of the Mac's data | `farpane-protocol` |
| Order, timing, retry of one connection, what the session allows | `farpane-session` |
| Formats, decoders, the sound reserve | `farpane-media` |
| How the picture gets to the screen | `farpane-canvas` |
| When a session is replaced or given up | `desktop/lifecycle.rs`, and its effects in `desktop.rs` |
| Anything that is saved | `Running::change`, and the type in `macs.rs` or `settings/` |
| Something only one system does | A file beside its user, with a counterpart for the other system |

Start with the smallest owner that can enforce the rule. A new module is worth it when it has a rule of its own that can be tested alone. A new crate, a new store or one more buffer needs a measured benefit.

Update this document when an owner, a dependency between crates or the reason for a design changes.

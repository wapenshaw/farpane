# CLAUDE.md

This file guides coding agents that work in this repository. People find the same project in [CONTRIBUTING.md](CONTRIBUTING.md).

Farpane is a desktop client, in Rust and GPUI, that controls a Mac through macOS' own Screen Sharing service. Nothing is installed on the Mac. The app runs on Windows, which is the reference, and on Linux, as one program for Wayland and X11. CI builds, lints and tests the workspace on both, so code that talks to Windows needs `#[cfg(windows)]` and a Linux counterpart beside it.

## Commands

CI runs only on pull requests and by hand, so run its checks before a commit:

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

[docs/BUILDING.md](docs/BUILDING.md) has FFmpeg, the scripted Mac and the installers, and [CONTRIBUTING.md](CONTRIBUTING.md) the tests that need FFmpeg. [docs/TESTING.md](docs/TESTING.md) says which checks a change needs and how to treat a failure that depends on timing.

Never raise the version by hand: release-please does, from the commits (`docs/SPEC.md`, section 8). A `feat:` or `fix:` subject is a line of the changelog that users read.

## Architecture

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the crate graph, ownership, connection lifecycle and reasons for these boundaries. Start with the smallest owner that can enforce the behavior.

- Route saved profile edits through `Running::change`. Leave drafts, focus and animation in the windows. Coordinate changes to `home.rs`, `running.rs` and profile writes under one integration owner.
- Keep transition decisions in `desktop/lifecycle.rs` and effects in Desktop. Keep session writes serialized and frame uploads off the GPUI state path.
- Keep the independent scripted peer and the real-Mac probe separate. Preserve the peer's own sign-in and record implementations.
- Prefer a module in the existing crate when it has a distinct invariant. A new crate, storage engine or buffer needs a demonstrated benefit.

## Rules that the code depends on

`docs/SPEC.md`, section 5, has these in full, with the reasons.

- **Sign-in fails closed.** If SRP is missing, the Mac's proof is wrong or encryption does not start, the attempt ends. Never fall back to a weaker sign-in.
- **A saved Mac has one address.** Several were built and removed, as they made saving and signing in too complicated. `docs/SPEC.md`, N4, says what it would take to bring them back.
- **Settings that cannot be read or copied are never written over** (`Closed` in `macs.rs`), and passwords are left alone then too.
- **Old files are deleted only by their exact names** (`keep_newest` in `folders.rs`), and never one that is being written. Statistics of versions up to 27 December 2026 are not Farpane's to delete.
- **The names and the content of saved passwords never change** (`name` in `credential_manager.rs`, `binding` in `vault.rs`), or every user has to type them again. The same holds for the attributes in `secret_service.rs` once Farpane for Linux is released.
- **View only is enforced in the session**, not only in the window, because the Mac still accepts input from a viewer that asked to observe.
- **What belongs together keeps its order, and what takes a while must still be allowed when it takes effect.** A paste gets the copy that was made before it, also when either has to wait. Whatever ends a permission (sharing, pictures, view only, the session) throws away what is on its way: `start_over` and `expect_nothing` in `desktop/clipboard.rs`, `withdraw_copies` and `forget` in `session/early.rs`.
- **One display change or media offer at a time.** Overlapping ones are reported to crash the Mac's capture service.
- **Never leave the Mac without a viewer while switching.** It may lock itself. Overlap the sessions when possible. When the first must end, use the holding connection described in docs/ARCHITECTURE.md.
- **Never log** passwords, keys, clipboard contents, pictures, or the names of people and computers.

Unsafe code is allowed only in the adapters that are marked `#[allow(unsafe_code)]`; the crates deny or forbid it elsewhere. Look for an existing adapter first, and register window callbacks only through `subclass.rs`. `docs/ARCHITECTURE.md` has the review rules and a count of the blocks for each file, which changes with them.

## Testing the app's windows

Give saved Macs in a test IDs that start with `try-`, and connect them to `fake-mac`. Never copy a real `macs.json`: its entries still have the real Mac's address, and without `--folder` they share its saved password.

For layout changes, make the captures and checks in `docs/TESTING.md`, under "Trying the app and its windows".

A development build ends at once if it is started without `--folder`, or with a folder that the real settings are or were in (`%LOCALAPPDATA%\Farpane` and `%APPDATA%\Farpane`), unless `FARPANE_REAL_SETTINGS=1` is set. Never set that in a script or a test: such a start signs in to the user's own Mac. Use `tools\try-window.ps1` to click and type in a window and to take pictures of it. Its `window` step goes on in another window of the same Farpane, and `ended` checks that it ends by itself. It refuses the real folders, IDs without `try-`, and addresses that are not on this PC, and sets `FARPANE_ONLY_HERE=1`, with which Farpane connects to nothing beyond this PC (`address::open`), does not search the network and asks no server beyond this PC for updates. Use it for every start by a script, and end only processes that you started, by their ID, as the user's own Farpane may be running.

## Conventions

- Commit subjects are a type and a sentence in the past tense, such as `fix: deleted only the Mac that the question was about`.
- Every document says what is true now. Update `docs/SPEC.md` with a product decision, `docs/ARCHITECTURE.md` when ownership or design reasoning changes, `docs/TESTING.md` with a result and `docs/BACKLOG.md` with a feature. Take out what was fixed or replaced.
- Say which system and hardware a result comes from, and tell skipped, unavailable and failing tests apart. Lint for another target does not run its tests.
- A new dependency of the app needs a license on the list in `installer/licenses.ps1`, or the installer does not build. Only the maintainer accepts others, in `licenses-accepted.txt`.
- Everything in the repository is public. Never write a real name, account, address, computer name or home path into a file, a commit or a test.

## Where to read more

- [docs/GUIDE.md](docs/GUIDE.md): the user guide, which the website shows too
- [docs/BUILDING.md](docs/BUILDING.md): building, FFmpeg, trying it without a Mac, and the installers
- [docs/SPEC.md](docs/SPEC.md): behavior, trust rules and product decisions
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): crates, threads, state machines, storage, platform adapters and unsafe code
- [docs/TESTING.md](docs/TESTING.md): what was tested, on what, and what was not
- [docs/BACKLOG.md](docs/BACKLOG.md): what is missing, and what was left out
- [docs/REFERENCES.md](docs/REFERENCES.md): other projects that were looked at, and what may be used of them. Keep their names out of the other documents

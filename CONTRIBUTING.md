# Contributing to Farpane

Farpane controls real computers and handles real passwords. Changes are therefore small, tested against a scripted Mac, and clear about what was seen on real hardware and what was not.

For anything larger than a fix, open an issue first. [BACKLOG.md](docs/BACKLOG.md) lists what is wanted and what was decided against. The [code of conduct](CODE_OF_CONDUCT.md) applies in issues and pull requests.

[BUILDING.md](docs/BUILDING.md) says how to build Farpane, how to try it without a Mac, and how to make the installers.

## Check a change

Run the three checks of the [CI workflow](.github/workflows/ci.yml) before you submit a change. CI runs them on Windows and Linux for every pull request, so code that talks to Windows needs `#[cfg(windows)]` and a Linux counterpart beside it.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings -D clippy::undocumented_unsafe_blocks
cargo test --workspace --locked
```

To run a single test, or one file of integration tests:

```sh
cargo test --locked -p farpane-protocol srp::tests::trusted_groups_are_safe_primes
cargo test --locked -p farpane-session --test session
```

[TESTING.md](docs/TESTING.md) says which test covers which behavior, and what to exercise for each kind of change.

### Tests that need FFmpeg

Tests that are marked `#[ignore]` say what they need. Most of them need [FFmpeg's libraries](docs/BUILDING.md#ffmpeg). Name the folder that has them in `FARPANE_FFMPEG`:

```powershell
$env:FARPANE_FFMPEG = "<folder with avcodec-63.dll>"
cargo test --locked -p farpane-media --lib -- --include-ignored
cargo test --locked -p farpane-session --test video -- --include-ignored --test-threads=1
```

The `recording` tests of `farpane-media` also need recordings that are not in the repository (`FARPANE_RECORDINGS`) and certain graphics cards. The CI workflow has the list of tests to skip without them.

## Conventions

- **Commits.** A subject is a type and a sentence in the past tense, such as `fix: deleted only the Mac that the question was about`. The subject of a `feat:` or `fix:` becomes a line of the changelog, so write it for someone who uses Farpane.
- **Versions.** Never change the version by hand. [release-please](https://github.com/googleapis/release-please) derives it from the commits, as [SPEC.md](docs/SPEC.md#8-updates-versions-and-releases) describes.
- **Documents.** They say what is true now. Update [SPEC.md](docs/SPEC.md) with a change of behavior, [ARCHITECTURE.md](docs/ARCHITECTURE.md) with a change of design or ownership, [TESTING.md](docs/TESTING.md) with a result and [BACKLOG.md](docs/BACKLOG.md) with a feature. Take out what was fixed or replaced.
- **Evidence.** Say which hardware and system you used. A test with the scripted Mac shows how Farpane behaves. It does not show how a real Mac behaves.
- **Unsafe code** is allowed only in the adapters that are marked `#[allow(unsafe_code)]`. [ARCHITECTURE.md](docs/ARCHITECTURE.md#unsafe-code) has the rules and a count for each file, which changes with them.
- **Dependencies.** A new dependency of the program needs a license on the list in [installer/licenses.ps1](installer/licenses.ps1), or the installer does not build. Only the maintainer accepts other licenses.
- **Code of other projects** may be used only as [REFERENCES.md](docs/REFERENCES.md#what-may-be-used-of-them) allows, with its notice in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
- **Private data.** Never put a real address, account, computer name, password, clipboard content or picture of a real desktop into a commit, an issue or a log.

## License

By contributing you agree that your contribution is under the [MIT License](LICENSE), like the project.

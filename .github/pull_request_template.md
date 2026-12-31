## What changes, and why

<!-- A few lines, and a picture if it can be seen. -->

Closes #

## How you know that it works

<!--
A test that failed before and passes now, or what you saw before and after.
Name the system and the hardware. If you tried it only with the scripted Mac,
say so: a real Mac can behave differently.
-->

## Before merging

- [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings -D clippy::undocumented_unsafe_blocks` and `cargo test --workspace --locked` pass.
- [ ] A test covers the new behavior, and the documents say what is true now.
- [ ] Each commit is one change, with a subject like `fix: deleted only the Mac that the question was about`. Pull requests are rebased, so these subjects become the history and the changelog.
- [ ] The version and `CHANGELOG.md` are untouched. release-please changes them.
- [ ] No real address, name, password or picture of a real desktop is in it.

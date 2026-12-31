# Security policy

## Report a vulnerability

Report a security problem privately, through GitHub's [private vulnerability reporting](https://github.com/wapenshaw/farpane/security/advisories/new). Do not open a public issue for it. Say what you found, how to reproduce it, and which version or commit you tested. Leave out real passwords, addresses and names.

These are examples of what to report:

- Farpane signs in, or goes on, although the Mac did not prove that it knows the account, or although encryption did not start.
- A Mac, or someone between the two computers, can write outside the folder for received files, run a program or read memory of Farpane.
- Input, clipboard contents or files reach a Mac in view only, after the user withdrew the permission, or in another session than the one they were meant for.
- A password, clipboard contents, a picture, or the name or address of a person or computer appears in the log, the statistics or the exported diagnostics.
- A link or a shared file makes Farpane contact a computer before the user confirms it.
- An update is installed that differs from what the update feed describes.

## Supported versions

Only the latest release and the `main` branch receive fixes.

## What Farpane protects, and what it does not

- **Sign-in.** Farpane uses the Secure Remote Password protocol (SRP). The password never leaves the computer, and the Mac has to prove that it knows the account's verifier. If any step fails, the attempt ends.
- **The Mac's identity.** SRP proves that the other side knows the account. It does not prove which computer it is, and Farpane makes no such claim.
- **Encryption.** Every session is encrypted. The records that macOS uses over TCP have an unkeyed checksum and no authentication code, so Farpane calls them encrypted and does not call them tamper-proof. This is a property of Apple's protocol.
- **Passwords.** They are kept in Windows Credential Manager or in the Linux Secret Service, never in a file. A program that runs under your own account can read them there.
- **Updates.** An update is downloaded over HTTPS and compared with the size and the SHA-256 in the feed. These are signed for one version and one system, and Farpane takes no update without that signature. The key is a secret of the workflow that publishes releases.
- **Downloads.** GitHub builds every release from this repository and records that for each file. `gh attestation verify <file> --repo wapenshaw/farpane` checks it. The installer and the program for Windows are also signed.

[SPEC.md](docs/SPEC.md#5-session-and-trust-rules) has the complete rules.

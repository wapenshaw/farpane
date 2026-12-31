# Microsoft Store

How Farpane gets into the Microsoft Store: what to do once, what to do for each release, and the answers for the forms there. [BACKLOG.md](BACKLOG.md), A17, says how far it is.

The Store has a package of its own (MSIX) with the same program as the installer. Microsoft signs it, so it needs no certificate. It is not on the release page, because Windows installs an unsigned package from nowhere.

## Once

1. Done: the name is reserved in [Partner Center](https://partner.microsoft.com/dashboard), with the Store ID `9P5Q2HLBWB6S`. [identity.json](../installer/store/identity.json) has the three values of **Product management → Product identity**. They are not secret. The Store refuses a package with others.
2. Fill in the forms with the answers below.

The privacy policy, the support page and the source are in the public repository. So submit only once that is public and its first release is out.

## For each release

The workflow **Release** makes the package and keeps it in its run as `microsoft-store`. With the four `PARTNER_CENTER_` secrets it also sends it to the Store. The first submission, and each one without those secrets, is made by hand:

1. Download it: `gh run download <run> -n microsoft-store`. On a PC, `installer\build.ps1` and then `installer\store.ps1` make the same package in `target\installer`.
2. In Partner Center, choose **Start update**, or **Start submission** the first time. Upload the file under **Packages**, and paste the changelog of the version into **What's new**.
3. Choose **Submit to the Store**. Microsoft usually takes up to three business days.

## Answers for the forms

**Pricing and availability:** all markets, public, free, without a trial.

**Properties**

- Category: Utilities & tools
- Personal information: yes, which makes the privacy policy required
- Privacy policy: `https://github.com/wapenshaw/farpane/blob/main/docs/PRIVACY.md`
- Website: `https://farpane.wapenshaw.dev`
- Support: `https://github.com/wapenshaw/farpane/issues`

**Age rating:** a utility. No violence, no gambling, no purchases, no contact between users, and no location or personal data is shared.

**Notes for certification** (under **Supplemental info → Additional Testing Information**)

> Farpane controls the user's own Mac through the Screen Sharing that is part of macOS. There is no Farpane account and no server of ours, so there is nothing to sign in to for a test.
>
> To see a session you need a Mac with Apple silicon on the same network, with System Settings → General → Sharing → Screen Sharing turned on. Choose Find Macs, or Add a Mac and type its address, and sign in with an account of that Mac.
>
> Without a Mac you can still open Farpane, add a Mac, look at all its settings, change the look, let Find Macs search the network, and see the message when a Mac does not answer.

**Restricted capability `runFullTrust`** (the field takes 500 characters)

> Farpane is a desktop program packaged as MSIX. It needs runFullTrust to run as the same program that our own installer provides. It decodes video on the graphics card, passes key combinations such as Alt+Tab on to the Mac in full screen, keeps passwords in Windows Credential Manager if the user asks for that, and saves files that the user drags from the Mac. It installs no driver or service, does not start with Windows, and does not update itself. Source: https://github.com/wapenshaw/farpane

## The listing, in English

**Name:** Farpane

**Short description**

> Your Mac, in a window on your Windows PC. Nothing to install on the Mac, and no account to create.

**Description**

> Farpane is a native Windows app that lets you access and control your Mac remotely using Apple's built-in Screen Sharing. Features various video modes, stereo audio, familiar keyboard shortcuts and seamless file transfers, all over an encrypted connection. Nothing to install on your Mac.
>
> PICTURE AND SOUND
> - Smooth video, up to 60 fps at 4K on a PC with a good graphics card
> - Small text that stays sharp, also from Retina screens
> - The Mac's sound on your PC
>
> SCREENS AND WINDOWS
> - Any of the Mac's monitors, and you can switch while connected
> - A virtual screen that grows and shrinks with your window
> - Several Macs at once, each in its own window
>
> KEYBOARD, FILES AND CLIPBOARD
> - The shortcuts you know: Ctrl+C copies, Ctrl+V pastes, and in full screen Alt+Tab goes to the Mac
> - Drag files and folders from one computer to the other
> - Copy text and pictures both ways, once you turn the clipboard on
>
> PRIVACY
> - Every session is encrypted and goes straight from one computer to the other
> - Passwords are kept only if you ask, in Windows Credential Manager
> - No account, no ads and no tracking
>
> WHAT YOU NEED
> A Mac with Apple silicon and Screen Sharing turned on: System Settings, General, Sharing. Farpane is tested with macOS 27. Away from home, use a VPN.
>
> Farpane is open source: github.com/wapenshaw/farpane. That is also where the source of the FFmpeg libraries is that come with it. Farpane is an independent project and is not affiliated with Apple. Mac, macOS and Screen Sharing are Apple's.

**Search terms:** remote desktop, screen sharing, mac remote, control mac, vnc client, mac on windows, remote access

**Screenshots:** PNG, 1366 × 768 or larger. The four pictures in [docs/images](images) are large enough, but have to be saved as PNG. Say below the one with a session that the Mac's desktop in it is a drawing.

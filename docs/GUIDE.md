# User guide

How to connect to your Mac with Farpane, and what to do when something does not work.

## Get your Mac ready

You need a Mac with Apple silicon. Farpane is tested with macOS 27, and 15 and 26 should work too.

1. On the Mac, open **System Settings → General → Sharing** and turn on **Screen Sharing**.
2. Click the small **i** beside it, choose **Only these users**, and add your own account.
3. Leave both options in there off: asking for permission to control the screen, and VNC viewers with a password.

If **Remote Management** is on, turn it off. macOS does not offer Screen Sharing beside it.

## Connect

1. Open Farpane and press **Find Macs**, or press **Add a Mac** and type its name or address.
2. Sign in with the user name and password of your account on the Mac.
3. Pick a screen and press **Connect**.

Farpane keeps the Mac with its settings, so the next time you only press **Connect**. It keeps the password only if you turn on **Remember password**.

### Away from home

Use a VPN such as Tailscale or WireGuard, and connect to the Mac's address in it. Do not open the Mac's port 5900 to the internet.

If a firewall is in the way, Farpane needs TCP port 5900. Smooth video and sound also need the UDP ports 5900 to 5902.

## Choose the quality

| Quality | When to use it |
|---|---|
| **Auto** | Most of the time. It picks Smooth where that works, and Standard elsewhere |
| **Smooth** | Video, movement and everyday work. It shows the main monitor or a virtual screen, and a Mac serves only one computer with it at a time |
| **Standard** | The Mac's other monitors, and networks that Smooth does not get through |
| **Exact** | When each pixel has to be right, for example to check colors. It needs a fast network |

Smooth needs a graphics card or a fast processor that decodes HEVC video. **Network limit** in the settings keeps it from taking more than you want.

### Virtual screen

Instead of one of its monitors, the Mac can show a screen that exists only for you, in a size that you choose. While you use it, the Mac's own monitors are off.

## Keys

Ctrl+C, X, V, A, Z, Y, F and S do on the Mac what they do on your PC. **Mac-like keys** turns that off, and Ctrl is then the Mac's Control key. **Send Ctrl as Ctrl** is for a terminal on the Mac, where Ctrl+C has to interrupt.

| On your PC | On the Mac |
|---|---|
| Alt | Option |
| Windows key, in full screen | Command |
| **Settings → Press on the Mac** | Mission Control, Spotlight, Force Quit, Lock Screen and Command+Tab |

These keys always stay with Farpane:

| Keys | What they do |
|---|---|
| Ctrl+Alt+Enter | Full screen on and off |
| Ctrl+Alt+Home | Brings up the bar |
| Ctrl+Alt+I | Shows the statistics |

In full screen, the bar goes away after four seconds. Move the pointer to the middle of the upper edge to bring it back.

## Copy text, pictures and files

**Text and pictures.** The clipboard is not shared until you turn it on, under **Clipboard** in the settings. Pictures have a switch of their own. On Linux, they only go to the Mac.

**Files to the Mac.** Drag files or folders onto the picture and let go over the folder on the Mac where you want them.

**Files from the Mac.** Drag them on the Mac to the target below the bar, or out of the window. They land in your Downloads folder.

A file with the same name is never overwritten.

## When it does not work

**Check connection** in the settings of a Mac shows which step fails. It never sends your password.

### The Mac cannot be reached

- Wake the Mac. A Mac that sleeps does not always answer.
- See whether **Screen Sharing** is still on.
- Try its address instead of its name. It is in **System Settings → Network**.
- On another network, check that the VPN is on, on both sides.

### The Mac refuses the sign-in

- Use the password of your account on the Mac, not the PIN of your PC and not that of your Apple Account.
- Check that your account is in the list under **Only these users**. The Mac gives the same answer for a wrong password and for an account that may not connect.

### The picture is slow, or Smooth does not start

- Some VPNs and company networks block UDP. Use **Standard** there.
- If another computer uses Smooth with this Mac, the Mac refuses a second one. **Standard** still connects.
- Set a **Network limit** if others share a slow connection with you.

### The Mac's own monitors stay dark

A virtual screen turns them off. They come back a few seconds after you disconnect.

### Report a problem

**Save to a file…** beside **Diagnostics** in Farpane's settings writes the log, without names and addresses. Attach it to [an issue on GitHub](https://github.com/wapenshaw/farpane/issues).

## Update and remove

Farpane looks for a new version once a day and tells you. You can turn that off in its settings. The Windows installer and the AppImage update themselves when you say so. For the portable zip, the .deb, the .rpm and the .flatpak, download the new file.

If you remove a Mac in Farpane, its saved password goes too. Uninstalling Farpane leaves your saved Macs and passwords where they are, so remove the Macs first if you want them gone. [Privacy](PRIVACY.md) says what is kept where.

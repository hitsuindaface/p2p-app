# Installing the p2p-app test build

This page is for the people who test the app with us. It takes about five minutes.

## 1. Download the right file

Open the release page you were sent (under **Releases** on
<https://github.com/hitsuindaface/p2p-app/releases>) and download one file from
**Assets**. `x.y.z` below is the version number, for example `0.1.0`.

| Your computer | Download |
| --- | --- |
| Windows 10 or 11 | `p2p-app_x.y.z_x64-setup.exe` |
| Mac (Apple silicon or Intel) | `p2p-app_x.y.z_universal.dmg` |
| Ubuntu, Debian or Linux Mint | `p2p-app_x.y.z_amd64.deb` |
| Any other 64-bit Linux | `p2p-app_x.y.z_amd64.AppImage` |

The `.msi` file is the same Windows app as a different kind of installer; you only
need one of them. The `p2p-app-cli-...` files are a terminal version for the
team's own tests. You do not need them.

## 2. Install it and get past the warning

The app is not code-signed (that needs a paid certificate), so your system warns
you that it does not know who made it. That is expected for this test.

### Windows

1. Double-click `p2p-app_x.y.z_x64-setup.exe`.
2. A blue box says **"Windows protected your PC"**. Click **More info**, then
   **Run anyway**.
3. Follow the installer. Then start **p2p-app** from the Start menu.

If Windows Firewall asks whether p2p-app may use the network, allow it for
**private networks**. Without that, the app cannot find other computers on the
network.

### macOS

1. Double-click `p2p-app_x.y.z_universal.dmg` and drag **p2p-app** into
   **Applications**.
2. Open **Applications** and double-click **p2p-app**. macOS says it
   **"cannot be opened because the developer cannot be verified"** (or "Apple
   could not verify ..."). Click **Done** or **Cancel**, not "Move to Trash".
3. Allow it, in one of two ways:
   - **macOS 14 and older:** right-click (or Control-click) **p2p-app** in
     Applications, choose **Open**, then **Open** again.
   - **macOS 15 and newer:** open **System Settings → Privacy & Security**,
     scroll down to the message about p2p-app and click **Open Anyway**. Enter
     your password, then click **Open Anyway** once more.
4. If macOS instead says the app **"is damaged and can't be opened"**, or the
   steps above do not work, open **Terminal** and run:

   ```bash
   xattr -dr com.apple.quarantine /Applications/p2p-app.app
   ```

   Then open the app normally.

If macOS asks whether p2p-app may find devices on your local network, click
**Allow**.

### Linux

**Ubuntu, Debian, Linux Mint (`.deb`):** in a terminal, in the folder you
downloaded to:

```bash
sudo apt install ./p2p-app_x.y.z_amd64.deb
```

Then start **p2p-app** from your app menu, or run `p2p-app` in a terminal.

**AppImage:** make the file executable, then run it:

```bash
chmod +x p2p-app_x.y.z_amd64.AppImage
./p2p-app_x.y.z_amd64.AppImage
```

If the AppImage says it needs FUSE, install it (`sudo apt install libfuse2` on
Ubuntu 22.04, `libfuse2t64` on Ubuntu 24.04) or use the `.deb`.

## 3. Before you test: the network

- **Same network (LAN):** both computers must be on the same Wi-Fi or wired
  network, and the network must allow multicast, which the app uses to find
  other computers nearby. Most home networks do. Some school, office, guest and
  hotel networks do not; a phone hotspot usually works.
- **Internet:** if the computers are on different networks, both must be online.
  Finding each other then takes up to about a minute.

## 4. First start: name and passphrase

The first time you open the app, it asks for a name and a new passphrase of at
least 8 characters. The passphrase encrypts everything the app saves on your
computer, and you enter it every time you open the app. Write it down: nobody
can recover a forgotten passphrase. If you forget it, start fresh (next
section).

## 5. Starting fresh

The app keeps your identity (your key and name), your contacts and the ones you
have marked as verified in an encrypted database (`p2p.db`), next to the app
window's own data, in one folder per computer:

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\dev.p2papp.desktop` (type it into the Explorer address bar) |
| macOS | `~/Library/Application Support/dev.p2papp.desktop`, and `~/Library/WebKit/dev.p2papp.desktop` |
| Linux | `~/.local/share/dev.p2papp.desktop` (or `$XDG_DATA_HOME/dev.p2papp.desktop` if you set that variable) |

Your data is in the `profiles/default` folder inside it. To start as a brand-new
user, quit the app and delete the folder(s) above. The next start makes a new
identity and asks for a name and passphrase again; other testers will see you
as a new person.

## 6. Uninstalling

- **Windows:** **Settings → Apps → Installed apps**, find **p2p-app**, then
  **Uninstall**. The uninstaller has a box **"Delete the application data"**;
  tick it to remove the folder above too.
- **macOS:** quit the app and drag **p2p-app** from **Applications** to the
  Trash. Delete the folders above to remove your data.
- **Linux (`.deb`):** `sudo apt remove p2p-app`, then delete the folder above.
- **Linux (AppImage):** delete the `.AppImage` file and the folder above.

## Something does not work?

Tell us which system and version you use (for example "Windows 11" or "macOS
15.2"), what you did, and what you saw. A screenshot helps.

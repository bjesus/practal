<div align="center">

<img
    src="data/icons/io.github.bjesus.Practal.svg"
    alt=""
/>

# Practal

</div>

**Practal** is a fork of [Fractal](https://gitlab.gnome.org/World/fractal/), the Matrix messaging app for GNOME written in Rust.

One of the main differences is that Practal takes a more practical and pragmatic approach to AI-assisted development (unlike upstream's [`AGENTS.md`](https://gitlab.gnome.org/World/fractal/-/blob/main/AGENTS.md)), allowing faster development without burning tokens on unnecessary ceremony.

## Added Features in Practal

Compared to upstream Fractal, Practal adds:

* **Spell checking**: Enable spell checking on your outgoing messages with correction suggestions and multi-language support.
* **Media Albums**: Consecutive photos and videos from the same sender are grouped into a responsive gallery grid with Previous/Next and Left/Right arrow navigation in the media viewer. Images also support zooming by scrolling or using pinch-to-zoom touch gestures. 
* **Voice Messages**: Record voice messages with a live scrolling waveform, preview and seek inline, and send them as Matrix voice messages with duration and waveform metadata.
* **GIF & Sticker Picker (Klipy)**: Search and send trending or queried GIFs and stickers directly from the message toolbar using a free Klipy API key configured in **Interface** settings.
* **Wider support**: Polls, Spoilers, Pinned messages and more are all fully supported.
* **Pinned Favorites & Tabbed Sidebar**: Pin favorite rooms as a compact icon bar at the top of the sidebar (with unread indicator rings), and switch between **Rooms** and **Low Priority** via bottom tabs with preserved scroll position.
* **In-Chat Search**: Search messages within a room (`Ctrl+F`) with live background history pagination and next/previous match navigation.
* **Chat Bubbles**: Optional chat bubble layout (your messages on the right, others on the left inside tinted bubbles).
* **Jump to reply**: Clicking on a message reply jumps back to the original message.
* **OTP Copy Code Button**: Notifications for messages containing a one-time verification code show a **Copy code** button to copy it to the clipboard.
* **Quick Chat Switching**: Press `Alt+1`–`Alt+9` to jump to the first 9 chats in the sidebar (including pinned favorites), with subtle number badges shown while holding `Alt`.
* **Forwarded message indicator**: A little indicator showing a message was forwarded.
* **Open attachment**: A button to open an attachment without saving it.
* **Selectable Message Text**: Select and copy portions of message text in both normal and bubble modes while preserving the message right-click menu. Also supports selecting and copying multiple messages, for easy export.
* **Quick Search & Composer Polish**: `Ctrl+K` room search automatically clears and closes when a chat is selected, plus a dedicated **Interface** tab in Account Settings.
* **Beeper Bridge Support**: Automatic Beeper bridge detection, bridge-aware room handling, and optional hiding of bridge bots from computed room names.
* **FLOE Encrypted Media (MSC4571)**: Decrypts FLOE-encrypted (`com.beeper.floe.v1` / `v3`) attachments used by Beeper bridges and displays placeholders instead of silently dropping unparseable messages.
* **Stability & Reliability**: Many small bugs, slowness issues and crashes were fixed. See the commit changelog for more information.

### Installing Practal (Flatpak)

You can install the latest Practal Flatpak bundle directly from GitHub Releases (if Flathub is configured for the GNOME runtime, Flatpak will pull it automatically):

```bash
curl -fLO https://github.com/bjesus/practal/releases/latest/download/practal-x86_64.flatpak && flatpak install --user -y practal-x86_64.flatpak && rm practal-x86_64.flatpak
```

Run it with `flatpak run io.github.bjesus.Practal`, and re-run the same command to update to a newer release.

### Installing Practal (Arch Linux / AUR)

On Arch Linux, the [`practal-bin`](https://aur.archlinux.org/packages/practal-bin) package is available on the AUR. Install it with your favorite AUR helper.

---

<div align="center">
<img
    src="screenshots/main.png"
    alt="Practal’s main window"
/>
</div>


Practal could never exist without [Fractal](https://gitlab.gnome.org/World/fractal/). For information about the general features, see the upstream project.

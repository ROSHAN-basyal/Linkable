# Linkable 2 design

One look for the phone app and the PC window. `docs/UX.md` says how it must feel; this file says what it looks like.

## 1. The idea

**A calm tool with one bright thing in it: the cursor.**

- **Petrol** is the colour of the link: what is on, moving, selected or tappable.
- **Marigold** is the colour of the cursor and means exactly one thing: *it is your turn*. The cursor, the dot on a terminal that
  waits for you, the badge that counts them. It is never decoration and never a button colour.
- **The slab** is the only loud shape: a dark terminal surface with `monospace` text, the same in light and dark mode.
  Terminals live on it. So do the two things you copy with your eyes from one device to the other: the command
  `linkable` and the six pairing digits. Nothing else gets a slab.
- Everything else is plain: text on the ground, hairlines between rows, one filled button per screen at most.
- **Monospace means "this exists on the PC, letter for letter"**: commands, terminal names, terminal text, the code. Never for headings or labels.

Not used: gradients, shadows as decoration, cards inside cards, emoji as icons, illustrations, all-caps labels, slogans, exclamation marks.

## 2. Colour

| token | light | dark | use |
|---|---|---|---|
| `ground` | `#F3F7F5` | `#101A19` | page background |
| `raised` | `#FFFFFF` | `#182423` | menus, sheets, dialogs, text fields, keys |
| `sunk` | `#E4EBE8` | `#0B1211` | bottom bar, key row, tracks |
| `line` | `#C6D2CE` | `#2C3D3A` | hairlines, field outlines (decorative) |
| `ink` | `#13211F` | `#E3ECE9` | text |
| `ink2` | `#4B5D59` | `#A0B3AE` | secondary text, icons |
| `petrol` | `#12615C` | `#83D0C5` | filled button, switch on, progress, links |
| `on-petrol` | `#FFFFFF` | `#05211E` | text on petrol |
| `petrol-soft` | `#CDE5E0` | `#1E443F` | selected item, held key |
| `on-petrol-soft` | `#0A3E3A` | `#C4ECE5` | text on it |
| `signal` | `#FFC24D` | `#FFC24D` | your turn: cursor, dot, badge |
| `on-signal` | `#2B1D00` | `#2B1D00` | text on signal |
| `signal-ink` | `#7A5200` | `#FFC24D` | "Needs you" as text; 1.5 px outline of a dot on `ground` in light mode |
| `brick` | `#A3301E` | `#FFA08A` | errors, End, Forget |
| `on-brick` | `#FFFFFF` | `#3F0E04` | text on a brick button |
| `brick-soft` | `#F9DFD8` | `#4C2018` | background of an error strip |

Contrast (WCAG), light / dark: ink on ground 15.4 / 14.7 · ink on sunk 13.7 / 15.7 · ink2 on ground 6.5 / 8.1 · ink2 on sunk 5.8 / 8.6 ·
petrol on ground 6.7 / 10.0 · on-petrol 7.3 / 9.5 · on-petrol-soft 9.0 / 8.4 · on-signal 10.2 · signal-ink on ground 6.4 / 11.1 ·
brick on ground 6.5 / 9.0 · on-brick 7.0 / 8.3. Everything that is text passes AA at any size.
State is never told by colour alone: there is always a word or a shape too.

### Slab and terminal palette
The slab is `#0B1312`, text `#DCE5E2` (14.7), dim text `#8FA39E` (7.1), cursor `#FFC24D` (11.7). In dark mode it has a 1 px `line` border.

| | black | red | green | yellow | blue | magenta | cyan | white |
|---|---|---|---|---|---|---|---|---|
| normal | `#33423F` | `#F07A63` | `#7CC58A` | `#E3B45C` | `#76AEE8` | `#CF97D6` | `#6CC7C3` | `#C9D4D1` |
| bright | `#768985` | `#FF9C86` | `#9ADDA6` | `#F6CF82` | `#9CC8F7` | `#E2B4E8` | `#93DFDB` | `#F4F8F7` |

A phone terminal follows the background of the terminal on the PC (`TermInfo.dark`), because programs choose their colours for it; when that
is unknown it is dark. There is no setting. Light: slab `#FBFCFB`, text `#1B2927`, cursor `#B87400`, and
`#1B2927 #B0301C #256B36 #7C5700 #1F5FA8 #86388F #0F6A68 #5C6B68` / `#6B7B77 #C5442F #2F7D42 #8C6400 #2F72C2 #9C4BA6 #1A7C79 #3B4A47`.

## 3. Type

| role | phone | PC |
|---|---|---|
| page title | system sans 24/32 medium | libadwaita `.title-2` or the header bar title |
| row title, button | 16/22 regular; buttons medium | default |
| supporting text | 14/20 `ink2` | `.dim-label`, `.caption` for times |
| tabs, bottom bar, keys | 13/16 medium | default |
| code, commands, terminal names | Adwaita Mono (bundled) | `.monospace` (Adwaita Mono on GNOME) |
| pairing code | Adwaita Mono 44, `123 456` | `.monospace` 40 px |

Adwaita Mono is what the terminal on a GNOME PC looks like, and it has the symbols that command-line tools draw with (`⏺ ✻ ⎿ ❯ ⠋`), which
many phones' own mono fonts lack. It is as wide as other mono fonts (0.6 em): about 57 columns at 12 sp on a usual phone. Numbers in lists use tabular figures. Text follows the system font size everywhere;
terminal text has its own size (pinch or menu).

## 4. Space, shape, motion, icons

- Steps of 4: 4, 8, 12, 16, 24, 32. Phone page margin 16, wide screens: content at most 600 dp, centred. Rows at least 56 dp, targets at least 48 dp.
- Radius: 6 keys and tabs · 10 buttons and fields (libadwaita's own) · 14 slab, menus, dialogs. Pills only for switches and badges.
- Depth: none, except menus and dialogs. Bars are told apart by `sunk` and a hairline.
- Motion explains a change and is over in 150 ms (fade or slide, ease-out). Only the cursor blinks. Pages follow the finger; the tab marker
  moves with them. With "remove animations" on, everything switches at once.
- Icons: 24 grid, 2 px line, round joins with small radii, open shapes like the app icon. PC: GNOME symbolic icons, no custom set.
- **App icon** (`docs/design/icon.svg`): a PC and a phone as two links of a chain, the cursor where they meet. `icon-symbolic.svg` is the
  one-colour 16 px version (tray, popups). Never draw it with text next to it inside the apps.

## 5. Words

Plain, short English. Sentence case. Say what happens and what to do, in that order. Name the PC and the phone by their names
("my-laptop"), not "the device". Buttons are verbs and keep their word everywhere: *Send files, Pair, Reply, Retry, Cancel, Open, End, Forget*.
No "please", "oops", "successfully", "seamless". No sentence that only repeats the heading.

| situation | text |
|---|---|
| connected | Connected |
| connecting, reconnecting | Connecting… |
| no Wi-Fi | Not on Wi-Fi. Join the same network as my-laptop. |
| PC not found | Can't find my-laptop. Is it awake and on this Wi-Fi? |
| not trusted any more | my-laptop no longer knows this phone. |
| wrong version | Linkable on my-laptop has a different version. Update both. |
| other | Couldn't connect to my-laptop. |
| terminal waits | Needs you |
| terminal works | Running |
| shell prompt | Ready |
| transfer | 12 of 48 MB · 11 MB/s · 4 s left |
| transfer resumes by itself | Continues when connected |

## 6. Phone app

Three places in a bottom bar (a rail on the left when the window is wider than it is high, or ≥ 600 dp): **Terminals** (start), **Files**, **Notifications**.
One more page, **PC and settings**, opens from the PC's name at the top right, or from the terminal menu. The keyboard covers the bar; on a phone lying on its side the rail makes room for it. The
dot of a waiting terminal is on the bar only while another place is open, because the tabs show it already.
System bars are transparent; content is drawn edge to edge.

### 6.1 Terminals
```
┌──────────────────────────────────┐
│▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔                   │  the open tab is a piece of the slab,
│▌Linkable-v2 claude●▐ api cargo   ⋮│  the marker slides with the finger
├▌▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▐─────────────┤
│▓                                 │
│▓ slab, edge to edge              │  tap: keyboard · swipe: next terminal
│▓                                 │  long press: select · pinch: text size
│▓ ▮                               │
├──────────────────────────────────┤
│Esc Tab Ctrl ← ↑ ↓ → Ctrl C …   ⏎ │  key row, scrolls; ⏎ pinned right while
├──────────────────────────────────┤  the keyboard is closed
│  Terminals     Files    Notific. │
└──────────────────────────────────┘
```
- **Tabs** 48 dp high, names in mono, folder in `ink`, program in `ink2`. A `signal` dot = needs you; the page's own menu has the rest.
- **Terminal text** starts 4 dp from the edge. Its cursor is the block the program asked for, in the text colour turned around (the terminal
  library offers no other); marigold cursors are the ones Linkable draws itself, on slabs.
- A phone lying on its side has no room for tabs while the keyboard is open; swiping and Ctrl+Tab still change terminals.
- **Key row** 48 dp (42 on low windows), keys 40 wide like those of the keyboard below, on `sunk`; its end fades when there is more: Esc, Tab, Ctrl, ←, ↑, ↓, →, Ctrl C, Shift Tab, Paste, `|`, `~`, `/`, `-`. Keys are flat; the pressed one is `petrol-soft`.
  Ctrl once: `petrol-soft`. Ctrl locked: filled `petrol` with a line under the word. Because Enter is pinned when the keyboard is closed, a question
  from an AI tool can be answered with arrows and Enter alone.
- **Menu (⋮)**: Text size − / +, Fit to phone or Actual size, End terminal, then the PC's name with its state (opens PC and settings).
- **Notices take the place of the key row**, whose keys would do nothing at that moment. So they never cover what the terminal says, and nothing moves.
  One sentence left, one action right (below it at large text sizes).
- **Phone view**: use the chosen text size and keep the cursor in view. **Fit to phone** fits the grid's width on the phone. Pinch to zoom, use two fingers to pan, or drag with one finger when zoomed. These actions leave the PC window and program dimensions alone.
- **Connecting**: slab with `Opening…` in dim text where the first line will be, and the cursor; only after 300 ms.
- **Reconnecting**: the last screen stays at 45 % with the notice `Connecting…`, or the reason and its button when the PC is gone. Typing is refused with a short vibration.
- **Ended**: the last screen stays fully readable, because that is what the user came for; notice: `Ended` (or `Ended with code 1`) and **Close**.
  One that ends while it is in front stays until **Close** or until the user turns to another page, also when the PC no longer lists it: the last words can be
  read, and the next terminal does not slide under an open keyboard. **Close** and **End** put the keyboard away.
- **Typing goes only to the page in front**, or to the one the pages are moving to; never to one that passes by. Typing also leaves the history.
- **Pasted text never presses Enter at its end**, from the key row and from the keyboard's own clipboard alike.
- **Not allowed**: `Terminals are off` · `Open Linkable on my-laptop and turn on Terminals for this phone.` (Files the same.)
- **None shared yet**: centred on the page, with the slab as a real prompt:
```
        No terminals yet
   ┌────────────────────────┐
   │ $ linkable▮            │
   └────────────────────────┘
   Type this in a terminal on my-laptop.
   It shows up here and stays open there.
```
- **PC offline**: the reason from section 5 as title, what to do as text, button **Try again**; `Not on Wi-Fi` offers **Wi-Fi settings**, `no longer knows this phone` offers **Pair again**.
- **Pasting several lines** asks only when the program has not turned on bracketed paste, because it would run them on arrival: `Paste 3 lines?` ·
  `Each line runs as soon as it is pasted.` · **Paste** / **Cancel**. The question goes away with the terminal or the connection. bash, zsh, fish and the AI
  tools do turn it on, so there it is never asked; a single line never asks either.
- **Links** ask first and show where they really go: `Open this link?` · the address · **Open** / **Copy**. Only web addresses can be opened.
- **End terminal** asks: `End this terminal?` / `claude in Linkable-v2 will be stopped.` **End** (brick) / **Cancel**.

### 6.2 Files
```
Files                    my-laptop ▸
─────────────────────────────────────
↑ Holiday.mp4                      ✕
  12 of 48 MB · 11 MB/s · 4 s left
  ━━━━━━━━━━━──────────────────────
↓ report.pdf
  From my-laptop · 14:02           (tap opens it)
↑ backup.zip                  Retry
  Not enough space on my-laptop
                                      
[            Send files             ]
```
Arrow up = to the PC, down = to the phone. Empty: `Files you send or receive show up here.` and one more line: `You can also use Share in any app.`
Finished rows leave with **Clear finished** at the end of the list. Received files say **Open**. Without a connection the reason and its button
stand above the list, and sending still works: files wait and say `Continues when connected`.

### 6.3 Notifications
```
Notifications            my-laptop ▸
Show on my-laptop                 (●)
Tell me when a terminal needs me  (●)
─────────────────────────────────────
Apps
[ Search                            ]
▣ WhatsApp                        (●)
▣ Gmail                           ( )
```
No access: instead of the switch, `Show this phone's notifications on my-laptop` · **Allow**.
Main switch off: the app list is dimmed. No app yet: `Apps appear here after their first notification.`

### 6.4 PC and settings
The PC's name and state; other paired PCs with **Use**; **Pair another PC**; **Forget**, quiet in the list, with `Forget my-laptop? You will have to pair again.`
*This phone*: only what is missing, one row each with **Allow** (`Show this phone's notifications on the PC`, `Tell me when a terminal needs me`); when nothing is missing: `Everything is allowed.`
Licences and version at the bottom. Text size is in the terminal's own menu, where its effect can be seen.

### 6.5 First run and pairing
1. `Connect to your PC` · `Type this in a terminal on the PC:` · slab `$ linkable pair▮` · `Or open Linkable there and choose Add phone. Then pick the PC here.`
   Below it the PCs found that are not open for pairing, and `Looking on this Wi-Fi…` (after 10 s without any: `Nothing found yet. The PC has to be awake and on the
   same Wi-Fi.`). As soon as a PC is ready, the instructions have done their work and the page is only `Choose your PC` and the list. Last row: **Enter an address** (a page of its own).
2. `Same number on my-laptop?` · slab with `123 456` · **Yes, same** (petrol) / **No**. After Yes the title becomes `Now confirm on my-laptop`.
3. `Connected to my-laptop` · up to three rows, each one sentence and a soft filled **Allow** button that becomes a tick · **Later**, or **Continue** once nothing is missing.
   The last button stays at the bottom edge, however low the window.
   `Show this phone's notifications on my-laptop.` · `Tell me when a terminal needs me.`
Failures are one sentence and one button: `Pairing isn't open on the PC. Type this in a terminal there:` with the slab · `The PC is pairing with another phone.` ·
`The numbers didn't match, so nothing was connected.` · `That took too long.` · `Can't reach the PC.` · **Try again**.

### 6.6 Android notifications (texts for the service)
Small icon `@drawable/ic_stat_linkable`, colour `@color/petrol_seed`.
- Channel *Connection* (min, no badge): `Connected to my-laptop` / `Looking for my-laptop` / `Sending 2 files · 40 %`.
- Channel *Terminals* (high): title and text from the PC, e.g. `Claude needs you` / `Linkable-v2`. Tapping opens that terminal.
- Channel *Files* (default): `report.pdf from my-laptop`, tapping opens it.

## 7. PC window (`linkable-app`)

A normal libadwaita window: Adwaita's own surfaces, type, widgets and dark mode. Linkable adds only its accent, the signal dot and the slab.

```css
:root { --accent-bg-color: #12615C; --accent-fg-color: #ffffff; --accent-color: #12615C; }
@media (prefers-color-scheme: dark) { :root { --accent-bg-color: #1C7D76; --accent-fg-color: #ffffff; --accent-color: #83D0C5; } }
.slab { background: #0B1312; color: #DCE5E2; border-radius: 12px; padding: 14px 16px; font-family: "Adwaita Mono", monospace; }
.slab .dim { color: #8FA39E; }  .slab .cursor { background: #FFC24D; min-width: 9px; min-height: 18px; }
.signal-dot { background: #FFC24D; border-radius: 99px; min-width: 9px; min-height: 9px; box-shadow: 0 0 0 1px alpha(#7A5200, .7); }
```
(White on `#1C7D76` is 4.9.) Errors use Adwaita's `.error`, End and Forget its `.destructive-action`.

**Window** 460 × 640, minimum 360 × 420, remembers its size. Header bar: view switcher **Home** / **Notifications** (moves to the bottom when narrow) and the main menu:
*Add phone, Send files…, Keyboard shortcuts, About Linkable*. Title for the window list: `Linkable`.
Shortcuts: Ctrl+O send files, Ctrl+N add phone, Ctrl+1/2 pages, Ctrl+W close, Ctrl+? shortcuts.

### 7.1 Home
```
        [ Home | Notifications ]        ≡
 Phone                          Add phone
 ┌──────────────────────────────────────┐
 │ Pixel 8                            ⌄ │
 │ Connected                            │
 └──────────────────────────────────────┘
 Terminals
 ┌──────────────────────────────────────┐
 │ Linkable-v2 · claude        ● Open ⋮ │
 │ Needs you                            │
 │ api · cargo                   Open ⋮ │
 │ Running                              │
 └──────────────────────────────────────┘
 Files                         Send files
 ┌──────────────────────────────────────┐
 │ ↓ IMG_2041.jpg                Open ⋮ │
 │   From Pixel 8 · 14:02               │
 └──────────────────────────────────────┘
```
`AdwPreferencesGroup`s in one scrolling, clamped (560 px) column.
- **Phone**: one expander row per phone. Subtitle: `Connected`, or `Last seen today 09:12`, or `Not connected yet`. Inside: switches *Notifications*,
  *Files*, *Terminals* (no subtitles) and **Forget phone** (asks: `Forget Pixel 8? It will have to pair again.`).
- **Terminals**: name in mono; subtitle `Needs you` (with dot), `Running` or `Ready`. **Open** opens a terminal window; hidden when one is open on the PC already.
  Menu: *End…* (asks `End this terminal?` / `claude in Linkable-v2 will be stopped.`). None: slab `$ linkable▮` and under it `Type this in any terminal to use it on your phone too.`
- **Files**: newest first, at most 20; active rows have a progress bar, the text of section 5 and a cancel button; done rows from the phone **Open** and *Show in folder*;
  failed rows the reason and, for files to the phone, **Retry**. None: `Drop files anywhere in this window.` *Clear finished* sits in the group header when it applies.
- **Dropping**: while files hover over the window, a 2 px accent outline inside the window and `Send to Pixel 8`. With several phones a small dialog asks which one.

### 7.2 Notifications
Rows, newest first: app icon 32 px, `WhatsApp · Mom` as title, the message (3 lines at most), time at the end; **Reply** when possible. Quiet ones that
arrived while disconnected say `Missed` before the time. Header action **Clear**. None: `Notifications from your phone show up here.`

### 7.3 States of the whole window
- **No phone paired**: `AdwStatusPage` with the app icon: `Connect your phone` · `Install Linkable on an Android phone on the same Wi-Fi, then pair it.` · **Add phone**.
- **Service not running**: `Linkable is not running` · `Phones can only connect while its background service runs.` · **Start**. Unit missing: `The background service is not installed. Run linkable setup in a terminal.` and no button.
- **Service restarts**: keep showing the last state, greyed out, for 3 s before the page above.

### 7.4 Pairing dialog (`AdwDialog`, 360 wide)
1. *waiting*: `Open Linkable on your phone` · `Choose this PC: my-laptop` · spinner · `Closes in 2:41` · Cancel
2. *compare*: `Same number on Pixel 8?` · slab `123 456` · **Yes, same** (suggested) / **No**
3. *confirmed*: the same page, buttons replaced by `Now confirm on Pixel 8.`
4. *done*: `Pixel 8 is connected` · closes itself after 2 s
5. *failed*: the reason in one sentence (as in 6.5) · **Try again** / Close

### 7.5 Reply window (`--reply`)
```
┌ WhatsApp · Mom ──────────────── ✕ ┐
│ Are you home?                     │
│ [ On my way                     ] │
│                            [Reply]│
└───────────────────────────────────┘
```
420 wide, as high as needed, not resizable. Title = app and sender. The message wraps, scrolls after 6 lines and can be selected. The field has the focus; Enter sends,
Shift+Enter adds a line, Esc closes. While sending the button shows a spinner; then the window closes. Failure keeps the text: `Couldn't send. Pixel 8 isn't connected.`

### 7.6 Popups on the PC
App name `Linkable`, app icon Linkable, title `WhatsApp · Mom`, body the message, image = the other app's own icon, actions **Reply** (when possible) and default = open the recent list.
Several new messages in one chat replace each other's popup. Files: `IMG_2041.jpg from Pixel 8`, action **Open**.

## 8. Accessibility

- Every control has a spoken name; icon-only buttons name the action (`End terminal`), tabs add their state (`api, cargo, needs you`).
- Everything works with a keyboard alone; focus is always visible.
- Works at 200 % font size and at 360 dp width: rows grow and wrap, nothing important is cut. File names and terminal names may shorten in the middle or end.
- New terminals and "needs you" are announced politely, terminal output by the terminal library's own live region.

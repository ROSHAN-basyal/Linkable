# How Linkable 2 must feel

The user wants something they never have to think about. Few screens, few words, no settings to understand first.

## Terminals (the heart of the app)
1. In any PC terminal, type `linkable`. One quiet line says it is shared; the shell continues as normal, with the
   same folder, colours, scrolling and mouse as before.
2. On the phone the Terminals tab shows it at once. Swipe left/right between terminals; a strip of named tabs on top
   (folder + program, dot when it needs you) shows where you are and jumps directly.
3. Type with the normal Google keyboard: suggestions, glide and voice typing all work. A slim key row above
   it has only what Gboard lacks: Esc, Tab, Ctrl (sticky), arrows, Ctrl+C, Shift+Tab, paste. No separate message box.
4. The PC terminal keeps its window size while either device types. The phone keeps its own text size and view. Pinch or pan with two fingers to see more, or choose **Fit to phone** from the terminal menu.
5. Closing the PC window does not stop the work. `exit`, or End on the phone or PC, does.
6. When an AI or a long command needs the user, the phone gets a notification that opens that terminal.
7. No lock or fingerprint.

## Notifications
- The PC popup is clearly from Linkable: Linkable's name and icon on top, then "WhatsApp · Mom", the message, and
  the app's own icon as the picture. Reply opens a small reply box.
- Old notifications never pop up. Missed ones wait quietly in the recent list.

## Files
- Phone: Android's Share menu, or a Send button. PC: drop files on the window, right-click, or `linkable send file`.
- Progress is visible, interruptions resume by themselves, and the result can be opened with one tap.

## Connection
- Pair once by comparing six digits. After that it connects by itself, quickly, every time.
- The state is always one of: Connected, Connecting…, or a plain reason with the one thing to do about it.

## Terminal agents

- Use `linkable ready` as the command for a separate terminal profile, or run it in any existing shell before starting an agent. The profile starts private. `linkable agent broadcast` and `linkable agent stop` change sharing without interrupting a conversation.
- Load [the Linkable skill](../skills/linkable-agent/SKILL.md) in an agent that supports Agent Skills or can read a skill file and run shell commands. Copy the `skills/linkable-agent` directory into the agent's skill search path. A CLI-only install can print the same file with `linkable agent skill`.
- Install the CLI in a directory on your PATH, such as `~/.local/bin`. From `desktop`, `cargo build --release -p lk-cli` builds it for your Linux system. `linkable setup` uses a systemd user service. `linkable daemon` can also run in the foreground.
- Ordinary questions can go to the paired phone when both devices are on the LAN. The phone shows buttons or an answer field. An answer returns separately from terminal typing.

## Left out on purpose
Phone file browsing, camera, calls, contacts, clipboard, screen mirroring, app launching, ring phone, touchpad/keyboard
control, Bluetooth, trusted Wi-Fi list, permanent PC notification, setup wizard, log screens, fingerprint lock, message box.

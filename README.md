# fingerglide

**Make the Apple Magic Mouse feel right on Linux.**

Out of the box, a Magic Mouse on Linux scrolls in coarse steps, and a click can
turn into a middle click that closes your tab. fingerglide gives you smooth
scrolling, clicks you can rely on, and a swipe to switch windows.

It runs quietly in the background, starts when you log in, and picks your mouse
up again whenever it reconnects.

## What you can do

| On the mouse | What happens |
|---|---|
| Move **one finger** up, down or sideways | Smooth scrolling, like on a touchpad |
| Click | Left click, even while another finger rests on the mouse |
| Raise your left finger a little and click with the right one | Right click |
| Click with **three fingers** | Middle click |
| Swipe sideways with **two fingers** | Switch windows, like Alt+Tab. Swipe again right away to go further |
| Hold the button and move a finger | Scroll while you select text |

## Will it work for me?

You need:

- a **Magic Mouse connected over Bluetooth**. It is made for the USB-C model;
  older ones should be recognised, but nobody has tried them yet.
- a Linux desktop with **systemd**, which most have. It was made and tested on
  Ubuntu 26.04 with GNOME (Wayland) and Linux 7.0.
- **Rust**, to build it: `sudo apt install cargo`, or see [rustup.rs](https://rustup.rs).

fingerglide is young, and so far it has been tuned to one person's hand. If it
misbehaves for you, that is worth [an issue](https://github.com/mrodiduger/fingerglide/issues).

## Install

```bash
git clone https://github.com/mrodiduger/fingerglide.git
cd fingerglide
./install/install.sh
```

At the end, the installer shows you **one `sudo` command** to paste yourself. It
adds [a small rule](install/70-fingerglide.rules) with two permissions. Nothing
else needs root, and fingerglide never runs as root.

That's it. Move a finger over your mouse!

### What the rule allows

- **Reading your Magic Mouse**, and no other device.
- **Creating virtual input devices.** This is how fingerglide scrolls and clicks
  for you. Linux cannot grant it to one program only, so *any* program you run
  could then move the pointer, click or type in your name. Steam and other tools
  ask for the same permission, so you may have granted it already.

If you do not trust the programs you run with that, do not install the rule.

## Make it yours

Try a setting in a terminal first. Only one program can use the mouse, so pause
the background one meanwhile:

```bash
systemctl --user stop fingerglide
fingerglide run --speed 0.9          # Ctrl+C to stop
systemctl --user start fingerglide
```

| Setting | Normally | What it does |
|---|---|---|
| `--speed` | `0.7` | How far pages scroll. Higher is faster |
| `--threshold` | `1.2` | How far a finger moves, in mm, before it scrolls. Raise it if pages scroll by accident |
| `--swipe` | `windows` | `never` turns the window swipe off |
| `--middle-click` | `on` | `never` turns middle clicks off |

To keep a setting, run `systemctl --user edit fingerglide` and enter:

```ini
[Service]
ExecStart=
ExecStart=%h/.local/bin/fingerglide run --speed 0.9
```

Then run `systemctl --user restart fingerglide`.

## If something is wrong

**Nothing happens.** See what fingerglide says:

```bash
systemctl --user status fingerglide
```

- *"waiting for the mouse"*: the mouse is off, or not connected over Bluetooth.
- *"No permission to read the mouse"*: run the `sudo` command from the
  installation, then switch the mouse off and on.
- *"Could not create a virtual device"*: restart the computer once, so that the
  rule from the installation takes effect.

**I just want my normal mouse back.** Stop it with
`systemctl --user stop fingerglide`. The mouse is back to normal at once.

**My clicks are misunderstood.** Practise! fingerglide asks for 40 clicks and
tells you how many it understood. Meanwhile, clicks do nothing else:

```bash
systemctl --user stop fingerglide
fingerglide practice my-clicks.rec
systemctl --user start fingerglide
```

A recording like this makes an issue much easier to solve. It contains mouse
movement, clicks and finger positions, and never the keyboard.

## Uninstall

```bash
sh ~/.local/share/fingerglide/uninstall.sh
```

This removes everything, and shows you the `sudo` command that removes the rule.

## Privacy

fingerglide has no network code, and its background service is not allowed to use
the network at all. It records nothing unless you ask it to with `practice` or
`--record`. Only you can read those files.

## Take part

Reports from other hands, mice and desktops help most. If you want to change how
it behaves, [how it works](docs/how-it-works.md) explains the few rules behind it
and how to measure whether a change is an improvement.

## Licence

[MIT](LICENSE). Not affiliated with Apple. Magic Mouse is a trademark of Apple Inc.

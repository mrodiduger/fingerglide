# fingerglide

**Make the Apple Magic Mouse feel right on Linux.**

Out of the box, a Magic Mouse on Linux scrolls in coarse steps, and a click can
turn into a middle click that closes your tab. fingerglide gives you smooth
scrolling, clicks you can rely on, and a swipe to switch windows.

It runs quietly in the background, starts with your computer, and picks your
mouse up again whenever it reconnects.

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
- **Linux 6.16 or newer** for the USB-C model. Older versions do not know this
  mouse. `uname -r` shows yours.
- a desktop with **systemd**, which most have. It was made and tested on Ubuntu
  26.04 with GNOME (Wayland). Others should work, but have not been tried.
- **Rust 1.75 or newer**, to build it: `sudo apt install cargo` on Ubuntu 24.04
  and later, or see [rustup.rs](https://rustup.rs).

fingerglide is young, and so far it has been tuned to one person's hand. If it
misbehaves for you, that is worth [an issue](https://github.com/mrodiduger/fingerglide/issues).

## Install

```bash
git clone https://github.com/mrodiduger/fingerglide.git
cd fingerglide
cargo build --release --locked
sudo ./install/install.sh
```

That's it. Move a finger over your mouse!

### Is that safe?

To scroll and click for you, fingerglide has to create a virtual mouse, touchpad
and keyboard. Many tools give that permission to your whole account, and then
*any* program you run could click and type in your name. fingerglide does not:

- it works as **an account of its own**, which nobody can log in to. The
  permission to read your Magic Mouse and to create virtual devices goes to that
  account, and not to yours.
- its background service has **no network, no access to your files**, and no
  other rights.
- the installer needs `sudo` to set this up. [Read it first](install/install.sh)
  if you like; it is short. The background service never runs as root, and
  `sudo fingerglide practice` gives root up before it touches any device.

What you should still know:

- You trust fingerglide itself with a virtual keyboard. It only ever presses
  Alt, Shift and Tab, but Linux cannot limit it to those.
- It works for the whole computer: for every account, and on the login and lock
  screens, where you need your mouse too.
- Other tools may already have given your account the same permission. Steam
  does, for game controllers, and fingerglide leaves that alone.

## Make it yours

Open the settings, change the line that starts with `OPTIONS=`, and restart:

```bash
sudo nano /etc/fingerglide.conf
sudo systemctl restart fingerglide
```

For example, `OPTIONS=--speed 0.9 --swipe never`.

| Setting | Normally | What it does |
|---|---|---|
| `--speed` | `0.7` | How far pages scroll. Higher is faster |
| `--threshold` | `1.2` | How far a finger moves, in mm, before it scrolls. Raise it if pages scroll by accident |
| `--swipe` | `windows` | `never` turns the window swipe off |
| `--middle-click` | `on` | `never` turns middle clicks off |

## If something is wrong

**Nothing happens.** See what fingerglide says:

```bash
systemctl status fingerglide
```

- *"waiting for the mouse"*: the mouse is off, or not connected over Bluetooth.
- *"Linux does not report its touches"*: your Linux is too old for this mouse, see
  [above](#will-it-work-for-me).
- *"No permission to read the mouse"* or *"Could not create a virtual device"*:
  restart the computer once, so that the permissions take effect.

**I just want my normal mouse back.** Stop it with
`sudo systemctl stop fingerglide`. The mouse is back to normal at once.

**My clicks are misunderstood.** Practise! fingerglide asks for 40 clicks and
tells you how many it understood. Meanwhile, clicks do nothing else:

```bash
sudo systemctl stop fingerglide
sudo fingerglide practice my-clicks.rec
sudo systemctl start fingerglide
```

A recording like this makes an issue much easier to solve. It contains mouse
movement, clicks and finger positions, and never the keyboard.

## Uninstall

```bash
sudo sh /usr/local/share/fingerglide/uninstall.sh
```

This removes everything, including the account and its permissions.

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

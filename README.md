# fingerglide (working title)

Prototype. Turns finger movement on a Magic Mouse into real touchpad scrolling
on Linux, using every step the mouse reports instead of the coarse wheel steps
the kernel driver makes from them.

One moving finger scrolls. Fingers that merely rest are ignored. Pinch and
swipes are not built yet.

## Try it

    cargo build --release
    sudo setfacl -m u:${USER}:r /dev/input/eventN    # `run` prints the right line
    ./target/release/fingerglide run --verbose

Ctrl+C stops it and the mouse is back to normal. Nothing is installed, and the
read permission is gone as soon as the mouse reconnects.

## Tuning

| Option | Default | Change it when |
|---|---|---|
| `--speed` | 0.7 | pages move too little (raise) or too far (lower) |
| `--threshold` | 1.2 | it scrolls by accident (raise) or starts late (lower) |
| `--motion-guard` | 0.02 | it scrolls while you move the mouse (raise) |

For a middle click, press left and right together: click with one finger on each
side of the centre. The right finger has to press, not just rest there, and a
click within 0.45 s of a left click stays a left click. A click with one finger is a left or right click, also in
the centre: the kernel driver would make that a middle click, which closes
browser tabs and pastes text when a finger just rests there.
`--middle-click` offers other rules: `fresh` (one finger that has just touched
down in the centre), `always` (the driver's rule) and `never`.

`run --record FILE` saves mouse movement, clicks and finger positions (never
the keyboard). `replay FILE` then shows what other options would have done.

## How it works

    mouse ─ evdev, grabbed ─┬─ movement, buttons ─────── virtual mouse
                            └─ finger positions ─ engine ─ virtual touchpad

- `src/engine.rs` decides what is a scroll and paces the output. No I/O; tested.
- `src/device.rs` reads the mouse and creates the virtual devices.
- `src/main.rs` is the command line, the event loop and the replay.

The output is shaped by libinput's touchpad rules (checked against 1.31.1): the
first 1.5 mm of a scroll are swallowed, short still touches are taps, and sudden
jumps are discarded.

## Known limits

- Stops when the mouse disconnects; start it again after reconnecting.
- Do not run it together with another Magic Mouse tool.
- Written for the USB-C model (004c:0323); older ones are recognised but untested.

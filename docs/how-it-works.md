# How it works

    events -> hand -> click  ----------> virtual mouse
                  \-> gesture -> pad -------> virtual touchpad
                          \-> switcher ---> virtual keyboard

fingerglide takes the mouse over from the desktop, reads where the fingers are,
and passes on what they mean through virtual devices. When it ends, however it
ends, the kernel gives the mouse back.

## The rules

1. **Read the hand once.** Every report of the mouse becomes facts about each
   finger: whether it is there, where, and whether it is a fingertip at all.
   Nothing else is used to decide.
2. **Only certain facts decide the button**: three fingers, or the mouse's own
   word that it was a right click. It has one switch and cannot feel which
   finger pressed it. The size of a contact and its growth were tried and do
   not tell.
3. **A moving finger scrolls**, unless it merely drifts, holds the mouse at the
   edge, or a click is going on. A button held for over 0.25 s is no click, so
   you can scroll while selecting text. Two fingers that set off sideways
   together do not scroll; if both go 5 mm, they switch windows.
4. **One gesture has one meaning until it ends.** A release matches its press, a
   straight scroll stays straight.
5. **In doubt, do the harmless thing**: a left click, or nothing. A wrong middle
   click pastes text or closes a tab.

A new problem should be solved by a better fact or a better number, measured on
recordings, not by a special case.

## Permissions

Creating virtual devices means being able to type and click for everybody, so
only the account `fingerglide` may do it. Three things have to stay true:

- The program file belongs to root. If people could change it, so could any
  program they run.
- The service takes no input except from the mouse and its settings file.
- Started with sudo, the program first creates the recording, as the person who
  typed sudo, and then becomes `fingerglide` for good. Everything else, and all
  reading of the mouse, happens after that.

## Measuring

    sudo systemctl stop fingerglide                # only one program can use the mouse
    sudo fingerglide practice mine.rec             # asks for 40 clicks, counts those understood
    sudo fingerglide practice --swipes swipes.rec  # records swipes and scrolls
    sudo fingerglide run --verbose --record x.rec  # records normal use
    fingerglide replay mine.rec                    # what the current code makes of a recording

Change the code, replay the same recordings, and compare. Git ignores `*.rec`
files, because they come from somebody's hand.

## The code

- `hand.rs`: the facts, and the measurements they rest on
- `click.rs`: which button a click is
- `gesture.rs`: when moving fingers scroll or swipe
- `pad.rs`: makes scrolls acceptable to libinput (checked against 1.31.1)
- `switcher.rs`: turns swipes into Alt+Tab
- `pipeline.rs`: joins them; the live mouse, recordings and tests all run this
- `device.rs`: the only part that talks to devices
- `account.rs`: gives up root
- `main.rs`: the command line

Run the tests with `cargo test`. They need neither a mouse nor root.

## Known limits

- The measurements come from one person's hand and one mouse.
- A right click is not recognised while the left finger rests firmly.
- It cannot run together with another Magic Mouse tool.

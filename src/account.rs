//! Which account the program works as. Only the account `fingerglide` may read
//! the mouse and create virtual devices. The background service runs as it from
//! the start; when a person starts the program with sudo, it gives up root for
//! good before it touches any device.

use std::ffi::CString;
use std::io;

/// Made by the installer, for this program alone.
const ACCOUNT: &str = "fingerglide";

fn check(r: libc::c_int) -> Result<(), String> {
    if r < 0 { Err(format!("Could not change the account: {}", io::Error::last_os_error())) } else { Ok(()) }
}

fn is_root() -> bool {
    // SAFETY: always succeeds.
    unsafe { libc::geteuid() == 0 }
}

/// Does `f` as the person who typed sudo, so that it can do no more, and leaves
/// nothing behind that belongs to root. Without sudo it simply does `f`.
pub fn as_the_person<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let id = |name| std::env::var(name).ok().and_then(|v| v.parse::<u32>().ok());
    let (true, Some(uid), Some(gid)) = (is_root(), id("SUDO_UID"), id("SUDO_GID")) else { return f() };
    // SAFETY: plain system calls; `gid` outlives the call that reads it.
    unsafe {
        check(libc::setgroups(1, &gid))?;
        check(libc::setegid(gid))?;
        check(libc::seteuid(uid))?;
        let result = f();
        check(libc::seteuid(0))?;
        check(libc::setegid(0))?;
        result
    }
}

/// Gives up root for good and becomes the account `fingerglide`. Does nothing
/// when the program does not run as root.
pub fn give_up_root() -> Result<(), String> {
    if !is_root() {
        return Ok(());
    }
    let name = CString::new(ACCOUNT).map_err(|e| e.to_string())?;
    // SAFETY: plain system calls; `name` outlives its use. The entry is read before anything else could
    // replace it, and the program has a single thread.
    unsafe {
        let entry = libc::getpwnam(name.as_ptr());
        if entry.is_null() {
            return Err("The account \"fingerglide\" does not exist. Install fingerglide first, see its README.".into());
        }
        let (uid, gid) = ((*entry).pw_uid, (*entry).pw_gid);
        check(libc::setgroups(1, &gid))?;
        check(libc::setgid(gid))?;
        check(libc::setuid(uid))?;
        check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
        if uid == 0 || libc::setuid(0) == 0 || libc::setgid(0) == 0 {
            return Err("Could not give up root.".into());
        }
    }
    Ok(())
}

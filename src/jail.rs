use crate::spec::Server;
use anyhow::{Context, Result, bail};
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

const CAP_VERSION_3: u32 = 0x2008_0522;

#[repr(C)]
struct CapHeader {
    version: u32,
    pid: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct CapData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

fn check(r: libc::c_int, what: &str) -> Result<()> {
    if r != 0 {
        bail!("{what}: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn confine(dir: &Path, uid: u32, gid: u32) -> Result<()> {
    let c = CString::new(dir.as_os_str().as_bytes())?;
    unsafe {
        check(libc::chroot(c.as_ptr()), "chroot")?;
        check(libc::chdir(c"/".as_ptr()), "chdir")?;
        for cap in 0..64 {
            libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0);
        }
        libc::prctl(libc::PR_CAP_AMBIENT, libc::PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0);
        check(libc::setgroups(0, std::ptr::null()), "setgroups")?;
        check(libc::setresgid(gid, gid, gid), "setresgid")?;
        check(libc::setresuid(uid, uid, uid), "setresuid")?;
        let mut hdr = CapHeader { version: CAP_VERSION_3, pid: 0 };
        let mut data = [CapData::default(); 2];
        check(libc::syscall(libc::SYS_capset, &mut hdr as *mut CapHeader, data.as_mut_ptr()) as libc::c_int, "capset")?;
        check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), "no_new_privs")?;
        check(libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0), "dumpable")?;
        libc::umask(0o022);
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
        let lim = libc::rlimit { rlim_cur: 1024, rlim_max: 1024 };
        libc::setrlimit(libc::RLIMIT_NOFILE, &lim);
    }
    Ok(())
}

pub fn command(s: &Server, args: &[&str]) -> Result<tokio::process::Command> {
    let (uid, gid) = s.spec.uid_gid()?;
    let dir = std::fs::canonicalize(&s.data_dir).with_context(|| format!("data dir of {}", s.spec.id))?;
    let mut cmd = tokio::process::Command::new("/proc/self/exe");
    cmd.arg("__fs")
        .arg(dir)
        .arg(uid.to_string())
        .arg(gid.to_string())
        .args(args)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    Ok(cmd)
}

pub fn kill_inside(dir: &Path) {
    let Ok(dir) = std::fs::canonicalize(dir) else { return };
    for _ in 0..40 {
        let mut found = false;
        if let Ok(rd) = std::fs::read_dir("/proc") {
            for e in rd.flatten() {
                let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
                if std::fs::read_link(e.path().join("root")).is_ok_and(|r| r == dir) {
                    found = true;
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
        }
        if !found {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

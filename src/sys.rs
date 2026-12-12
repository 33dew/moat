use anyhow::{Context, Result, bail};
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

const SYS_QUOTACTL_FD: libc::c_long = 443;
const PRJQUOTA: u32 = 2;
const Q_GETINFO: u32 = 0x800005;
const Q_GETQUOTA: u32 = 0x800007;
const Q_SETQUOTA: u32 = 0x800008;
const QIF_BLIMITS: u32 = 1;
const QIF_ILIMITS: u32 = 4;

const FS_IOC_FSGETXATTR: u64 = 0x801c_581f;
const FS_IOC_FSSETXATTR: u64 = 0x401c_5820;
const FS_XFLAG_PROJINHERIT: u32 = 0x200;

const LOOP_CTL_GET_FREE: u64 = 0x4C82;
const LOOP_CONFIGURE: u64 = 0x4C0A;
const LOOP_CLR_FD: u64 = 0x4C01;
const LOOP_SET_CAPACITY: u64 = 0x4C07;
const LO_FLAGS_AUTOCLEAR: u32 = 4;
const LO_FLAGS_DIRECT_IO: u32 = 16;

pub const CGROUP2_MAGIC: i64 = 0x6367_7270;
pub const XFS_MAGIC: i64 = 0x5846_5342;
pub const EXT4_MAGIC: i64 = 0xEF53;
pub const BTRFS_MAGIC: i64 = 0x9123_683E;
pub const ZFS_MAGIC: i64 = 0x2FC1_2FC1;
pub const OVERLAY_MAGIC: i64 = 0x794C_7630;

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
pub struct Dqblk {
    pub bhardlimit: u64,
    pub bsoftlimit: u64,
    pub curspace: u64,
    pub ihardlimit: u64,
    pub isoftlimit: u64,
    pub curinodes: u64,
    pub btime: u64,
    pub itime: u64,
    pub valid: u32,
}

#[repr(C)]
#[derive(Default)]
struct Dqinfo {
    bgrace: u64,
    igrace: u64,
    flags: u32,
    valid: u32,
}

#[repr(C)]
#[derive(Default)]
struct Fsxattr {
    xflags: u32,
    extsize: u32,
    nextents: u32,
    projid: u32,
    cowextsize: u32,
    pad: [u8; 8],
}

#[repr(C)]
struct LoopInfo64 {
    device: u64,
    inode: u64,
    rdevice: u64,
    offset: u64,
    sizelimit: u64,
    number: u32,
    encrypt_type: u32,
    encrypt_key_size: u32,
    flags: u32,
    file_name: [u8; 64],
    crypt_name: [u8; 64],
    encrypt_key: [u8; 32],
    init: [u64; 2],
}

#[repr(C)]
struct LoopConfig {
    fd: u32,
    block_size: u32,
    info: LoopInfo64,
    reserved: [u64; 8],
}

fn qcmd(cmd: u32) -> u32 {
    (cmd << 8) | PRJQUOTA
}

fn quotactl_fd(fd: RawFd, cmd: u32, id: u32, addr: *mut libc::c_void) -> io::Result<()> {
    let r = unsafe { libc::syscall(SYS_QUOTACTL_FD, fd, qcmd(cmd), id, addr) };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn open_dir(p: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(p).with_context(|| format!("open {}", p.display()))
}

pub fn project_quota_enabled(dir: &Path) -> bool {
    let Ok(f) = open_dir(dir) else { return false };
    let mut info = Dqinfo::default();
    quotactl_fd(f.as_raw_fd(), Q_GETINFO, 0, &mut info as *mut _ as *mut libc::c_void).is_ok()
}

pub fn set_project(dir: &Path, projid: u32) -> Result<()> {
    let f = open_dir(dir)?;
    let mut x = Fsxattr::default();
    if unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_FSGETXATTR as _, &mut x) } < 0 {
        return Err(io::Error::last_os_error()).context("FS_IOC_FSGETXATTR");
    }
    x.projid = projid;
    x.xflags |= FS_XFLAG_PROJINHERIT;
    if unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_FSSETXATTR as _, &x) } < 0 {
        return Err(io::Error::last_os_error()).context("FS_IOC_FSSETXATTR");
    }
    Ok(())
}

pub fn set_project_limits(dir: &Path, projid: u32, bytes: u64, inodes: u64) -> Result<()> {
    let f = open_dir(dir)?;
    let mut q = Dqblk { bhardlimit: bytes.div_ceil(1024), bsoftlimit: 0, ihardlimit: inodes, isoftlimit: 0, valid: QIF_BLIMITS | QIF_ILIMITS, ..Default::default() };
    quotactl_fd(f.as_raw_fd(), Q_SETQUOTA, projid, &mut q as *mut _ as *mut libc::c_void).context("quotactl Q_SETQUOTA")
}

pub fn project_usage(dir: &Path, projid: u32) -> Result<Dqblk> {
    let f = open_dir(dir)?;
    let mut q = Dqblk::default();
    quotactl_fd(f.as_raw_fd(), Q_GETQUOTA, projid, &mut q as *mut _ as *mut libc::c_void).context("quotactl Q_GETQUOTA")?;
    Ok(q)
}

pub fn statfs_type(p: &Path) -> Result<i64> {
    let c = CString::new(p.as_os_str().as_bytes())?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } < 0 {
        return Err(io::Error::last_os_error()).with_context(|| format!("statfs {}", p.display()));
    }
    Ok(s.f_type as i64)
}

pub struct Vfs {
    pub total: u64,
    pub free: u64,
    pub files: u64,
    pub ffree: u64,
}

pub fn statvfs(p: &Path) -> Result<Vfs> {
    let c = CString::new(p.as_os_str().as_bytes())?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } < 0 {
        return Err(io::Error::last_os_error()).with_context(|| format!("statvfs {}", p.display()));
    }
    let f = s.f_frsize as u64;
    Ok(Vfs { total: s.f_blocks as u64 * f, free: s.f_bavail as u64 * f, files: s.f_files as u64, ffree: s.f_ffree as u64 })
}

pub fn fs_name(magic: i64) -> &'static str {
    match magic {
        XFS_MAGIC => "xfs",
        EXT4_MAGIC => "ext4",
        BTRFS_MAGIC => "btrfs",
        ZFS_MAGIC => "zfs",
        OVERLAY_MAGIC => "overlay",
        0x0102_1994 => "tmpfs",
        _ => "other",
    }
}

pub fn fallocate(path: &Path, size: u64) -> Result<()> {
    let f = std::fs::OpenOptions::new().create_new(true).write(true).open(path).with_context(|| format!("create {}", path.display()))?;
    let r = unsafe { libc::fallocate(f.as_raw_fd(), 0, 0, size as libc::off_t) };
    if r < 0 {
        let e = io::Error::last_os_error();
        let _ = std::fs::remove_file(path);
        return Err(e).context("fallocate (not enough free space on the host?)");
    }
    Ok(())
}

pub fn fallocate_extend(path: &Path, size: u64) -> Result<()> {
    let f = std::fs::OpenOptions::new().write(true).open(path).with_context(|| format!("open {}", path.display()))?;
    if unsafe { libc::fallocate(f.as_raw_fd(), 0, 0, size as libc::off_t) } < 0 {
        return Err(io::Error::last_os_error()).context("fallocate (not enough free space on the host?)");
    }
    Ok(())
}

pub fn loop_refresh_capacity(dev: &Path) -> Result<()> {
    let f = std::fs::OpenOptions::new().read(true).open(dev).with_context(|| format!("open {}", dev.display()))?;
    if unsafe { libc::ioctl(f.as_raw_fd(), LOOP_SET_CAPACITY as _, 0) } < 0 {
        return Err(io::Error::last_os_error()).context("LOOP_SET_CAPACITY");
    }
    Ok(())
}

pub fn loop_attach(image: &Path) -> Result<(PathBuf, File)> {
    let ctl = std::fs::OpenOptions::new().read(true).write(true).open("/dev/loop-control").context("open /dev/loop-control")?;
    let backing = std::fs::OpenOptions::new().read(true).write(true).open(image).with_context(|| format!("open {}", image.display()))?;
    for _ in 0..16 {
        let n = unsafe { libc::ioctl(ctl.as_raw_fd(), LOOP_CTL_GET_FREE as _) };
        if n < 0 {
            return Err(io::Error::last_os_error()).context("LOOP_CTL_GET_FREE");
        }
        let dev = PathBuf::from(format!("/dev/loop{n}"));
        let lf = match std::fs::OpenOptions::new().read(true).write(true).open(&dev) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                std::thread::sleep(std::time::Duration::from_millis(20));
                continue;
            }
            Err(e) => return Err(e).with_context(|| format!("open {}", dev.display())),
        };
        let mut cfg = LoopConfig {
            fd: backing.as_raw_fd() as u32,
            block_size: 4096,
            info: LoopInfo64 { device: 0, inode: 0, rdevice: 0, offset: 0, sizelimit: 0, number: 0, encrypt_type: 0, encrypt_key_size: 0, flags: LO_FLAGS_AUTOCLEAR | LO_FLAGS_DIRECT_IO, file_name: [0; 64], crypt_name: [0; 64], encrypt_key: [0; 32], init: [0; 2] },
            reserved: [0; 8],
        };
        let name = image.as_os_str().as_bytes();
        let k = name.len().min(63);
        cfg.info.file_name[..k].copy_from_slice(&name[..k]);
        if unsafe { libc::ioctl(lf.as_raw_fd(), LOOP_CONFIGURE as _, &cfg) } < 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::EBUSY) {
                continue;
            }
            return Err(e).context("LOOP_CONFIGURE");
        }
        return Ok((dev, lf));
    }
    bail!("no free loop device")
}

pub fn loop_detach(dev: &Path) {
    if let Ok(f) = std::fs::OpenOptions::new().read(true).open(dev) {
        unsafe { libc::ioctl(f.as_raw_fd(), LOOP_CLR_FD as _) };
    }
}

pub fn mount_ext4(dev: &Path, target: &Path) -> Result<()> {
    let s = CString::new(dev.as_os_str().as_bytes())?;
    let t = CString::new(target.as_os_str().as_bytes())?;
    let fs = CString::new("ext4")?;
    let flags = libc::MS_NODEV | libc::MS_NOSUID | libc::MS_NOATIME;
    if unsafe { libc::mount(s.as_ptr(), t.as_ptr(), fs.as_ptr(), flags, std::ptr::null()) } < 0 {
        return Err(io::Error::last_os_error()).with_context(|| format!("mount {} on {}", dev.display(), target.display()));
    }
    Ok(())
}

pub fn umount(target: &Path) -> Result<()> {
    let t = CString::new(target.as_os_str().as_bytes())?;
    if unsafe { libc::umount2(t.as_ptr(), 0) } < 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EINVAL) {
            return Ok(());
        }
        return Err(e).with_context(|| format!("umount {}", target.display()));
    }
    Ok(())
}

pub fn is_mountpoint(p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (Ok(a), Some(parent)) = (std::fs::metadata(p), p.parent()) else { return false };
    std::fs::metadata(parent).map(|b| a.dev() != b.dev()).unwrap_or(false)
}

pub fn block_device_for(p: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(p).ok()?.dev();
    let (maj, min) = (libc::major(dev), libc::minor(dev));
    if maj == 0 {
        return None;
    }
    let sys = PathBuf::from(format!("/sys/dev/block/{maj}:{min}"));
    let real = std::fs::canonicalize(&sys).ok()?;
    let disk = if real.join("partition").exists() { real.parent()?.to_path_buf() } else { real };
    let uevent = std::fs::read_to_string(disk.join("uevent")).ok()?;
    let name = uevent.lines().find_map(|l| l.strip_prefix("DEVNAME="))?;
    let node = format!("/dev/{name}");
    Path::new(&node).exists().then_some(node)
}

pub fn chown(p: &Path, uid: u32, gid: u32) -> Result<()> {
    std::os::unix::fs::chown(p, Some(uid), Some(gid)).with_context(|| format!("chown {}", p.display()))
}

pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

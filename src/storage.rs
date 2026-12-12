use crate::spec::{Backend, Server, Spec};
use crate::sys;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Layout {
    pub root: PathBuf,
}

pub struct Usage {
    pub used: u64,
    pub limit: u64,
    pub inodes_used: u64,
    pub inodes_limit: u64,
}

const PROJID_BASE: u32 = 100_000;

impl Layout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn servers(&self) -> PathBuf {
        self.root.join("servers")
    }

    pub fn state_file(&self, id: &str) -> PathBuf {
        self.servers().join(format!("{id}.json"))
    }

    fn volume(&self, id: &str) -> PathBuf {
        self.root.join("volumes").join(id)
    }

    fn image(&self, id: &str) -> PathBuf {
        self.root.join("images").join(format!("{id}.img"))
    }

    fn mountpoint(&self, id: &str) -> PathBuf {
        self.root.join("mounts").join(id)
    }

    pub fn install_dir(&self, id: &str) -> PathBuf {
        self.root.join("install").join(id)
    }

    pub fn install_log(&self, id: &str) -> PathBuf {
        self.root.join("logs").join(format!("{id}-install.log"))
    }

    pub fn lock(&self, id: &str) -> Result<std::fs::File> {
        use std::os::fd::AsRawFd;
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(self.servers().join(format!(".{id}.lock")))?;
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } < 0 {
            return Err(std::io::Error::last_os_error()).context("lock server");
        }
        Ok(f)
    }

    pub fn ensure(&self) -> Result<()> {
        for d in ["servers", "volumes", "images", "mounts", "install", "logs"] {
            std::fs::create_dir_all(self.root.join(d)).with_context(|| format!("create {}", self.root.join(d).display()))?;
        }
        Ok(())
    }

    pub fn detect_backend(&self) -> Option<Backend> {
        if sys::project_quota_enabled(&self.root.join("volumes")) {
            return Some(Backend::Project);
        }
        if Path::new("/dev/loop-control").exists() && which("mkfs.ext4") {
            return Some(Backend::Loop);
        }
        None
    }

    pub fn load_all(&self) -> Result<Vec<Server>> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(self.servers()) else { return Ok(out) };
        for e in rd.flatten() {
            if e.path().extension().is_some_and(|x| x == "json") {
                out.push(serde_json::from_slice(&std::fs::read(e.path())?).with_context(|| format!("parse {}", e.path().display()))?);
            }
        }
        out.sort_by(|a: &Server, b| a.spec.id.cmp(&b.spec.id));
        Ok(out)
    }

    pub fn load(&self, id: &str) -> Result<Server> {
        let p = self.state_file(id);
        let raw = std::fs::read(&p).with_context(|| format!("server {id} does not exist"))?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub fn save(&self, s: &Server) -> Result<()> {
        let p = self.state_file(&s.spec.id);
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(s)?)?;
        std::fs::rename(tmp, p)?;
        Ok(())
    }

    fn next_projid(&self) -> Result<u32> {
        Ok(self.load_all()?.iter().filter_map(|s| s.projid).max().map_or(PROJID_BASE, |m| m + 1))
    }

    pub fn provision(&self, spec: &Spec, backend: Backend) -> Result<Server> {
        let (uid, gid) = spec.uid_gid()?;
        let id = &spec.id;
        let (data, projid) = match backend {
            Backend::Project => {
                let dir = self.volume(id);
                if dir.exists() {
                    bail!("{} already exists", dir.display());
                }
                std::fs::create_dir(&dir)?;
                let projid = self.next_projid()?;
                let r = sys::set_project(&dir, projid).and_then(|_| sys::set_project_limits(&dir, projid, spec.limits.disk, spec.limits.inodes));
                if let Err(e) = r {
                    let _ = std::fs::remove_dir(&dir);
                    return Err(e);
                }
                (dir, Some(projid))
            }
            Backend::Loop => {
                let img = self.image(id);
                let mnt = self.mountpoint(id);
                if img.exists() {
                    bail!("{} already exists", img.display());
                }
                sys::fallocate(&img, spec.limits.disk)?;
                let r = (|| -> Result<()> {
                    mkfs(&img, spec.limits.inodes)?;
                    std::fs::create_dir_all(&mnt)?;
                    attach(&img, &mnt)?;
                    let _ = std::fs::remove_dir(mnt.join("lost+found"));
                    std::fs::create_dir_all(mnt.join("data"))?;
                    Ok(())
                })();
                if let Err(e) = r {
                    let _ = sys::umount(&mnt);
                    let _ = std::fs::remove_file(&img);
                    return Err(e);
                }
                (mnt.join("data"), None)
            }
        };
        sys::chown(&data, uid, gid)?;
        let server = Server { spec: spec.clone(), backend, projid, io_device: sys::block_device_for(&data), data_dir: data.to_string_lossy().into_owned(), container_id: None, desired: Default::default(), installed: false, crashed: false, crashes: Vec::new(), install_error: None };
        self.save(&server)?;
        Ok(server)
    }

    pub fn ensure_mounted(&self, s: &Server) -> Result<()> {
        if s.backend == Backend::Loop {
            let mnt = self.mountpoint(&s.spec.id);
            if !sys::is_mountpoint(&mnt) {
                attach(&self.image(&s.spec.id), &mnt)?;
            }
        }
        Ok(())
    }

    pub fn usage(&self, s: &Server) -> Result<Usage> {
        match s.backend {
            Backend::Project => {
                let q = sys::project_usage(&self.root.join("volumes"), s.projid.unwrap_or_default())?;
                Ok(Usage { used: q.curspace, limit: q.bhardlimit * 1024, inodes_used: q.curinodes, inodes_limit: q.ihardlimit })
            }
            Backend::Loop => {
                let v = sys::statvfs(&self.mountpoint(&s.spec.id))?;
                Ok(Usage { used: v.total - v.free, limit: v.total, inodes_used: v.files - v.ffree, inodes_limit: v.files })
            }
        }
    }

    pub fn resize(&self, s: &Server, disk: u64, inodes: u64, running: bool) -> Result<()> {
        match s.backend {
            Backend::Project => {
                let u = self.usage(s)?;
                if disk < u.used || inodes < u.inodes_used {
                    bail!("server uses {} and {} inodes; the new limit is too small", crate::size::human(u.used), u.inodes_used);
                }
                sys::set_project_limits(&self.root.join("volumes"), s.projid.unwrap_or_default(), disk, inodes)
            }
            Backend::Loop => {
                let img = self.image(&s.spec.id);
                let mnt = self.mountpoint(&s.spec.id);
                let current = std::fs::metadata(&img)?.len();
                if disk == current {
                    return Ok(());
                }
                if disk > current {
                    self.ensure_mounted(s)?;
                    sys::fallocate_extend(&img, disk)?;
                    let dev = sys::block_device_for(&mnt).ok_or_else(|| anyhow::anyhow!("cannot find the loop device of {}", mnt.display()))?;
                    sys::loop_refresh_capacity(Path::new(&dev))?;
                    return run("resize2fs", &[dev.as_str()]);
                }
                if running {
                    bail!("stop the server before shrinking its disk");
                }
                let u = self.usage(s)?;
                if disk < u.used + (16 << 20) {
                    bail!("server uses {}; the new size is too small", crate::size::human(u.used));
                }
                crate::jail::kill_inside(Path::new(&s.data_dir));
                if sys::is_mountpoint(&mnt) {
                    sys::umount(&mnt)?;
                }
                let img_s = img.to_string_lossy().into_owned();
                let r = fsck(&img_s).and_then(|_| run("resize2fs", &[&img_s, &format!("{}K", disk / 1024)]));
                if r.is_ok() {
                    std::fs::OpenOptions::new().write(true).open(&img)?.set_len(disk)?;
                }
                attach(&img, &mnt)?;
                r
            }
        }
    }

    pub fn destroy(&self, s: &Server) -> Result<()> {
        let id = &s.spec.id;
        crate::jail::kill_inside(Path::new(&s.data_dir));
        match s.backend {
            Backend::Project => {
                let dir = self.volume(id);
                if dir.exists() {
                    std::fs::remove_dir_all(&dir).with_context(|| format!("remove {}", dir.display()))?;
                }
                if let Some(p) = s.projid {
                    let _ = sys::set_project_limits(&self.root.join("volumes"), p, 0, 0);
                }
            }
            Backend::Loop => {
                let mnt = self.mountpoint(id);
                if sys::is_mountpoint(&mnt) {
                    sys::umount(&mnt)?;
                }
                let _ = std::fs::remove_dir(&mnt);
                let img = self.image(id);
                if img.exists() {
                    std::fs::remove_file(&img)?;
                }
            }
        }
        let _ = std::fs::remove_dir_all(self.install_dir(id));
        let _ = std::fs::remove_file(self.install_log(id));
        let _ = std::fs::remove_file(self.servers().join(format!(".{id}.lock")));
        std::fs::remove_file(self.state_file(id)).ok();
        Ok(())
    }
}

fn attach(img: &Path, mnt: &Path) -> Result<()> {
    let (dev, handle) = sys::loop_attach(img)?;
    let r = sys::mount_ext4(&dev, mnt);
    if r.is_err() {
        sys::loop_detach(&dev);
    }
    drop(handle);
    r
}

fn fsck(img: &str) -> Result<()> {
    let out = Command::new("e2fsck").args(["-f", "-y", img]).output().context("run e2fsck")?;
    match out.status.code() {
        Some(0 | 1) => Ok(()),
        _ => bail!("e2fsck failed: {}", String::from_utf8_lossy(&out.stdout).trim()),
    }
}

fn run(bin: &str, args: &[&str]) -> Result<()> {
    let out = Command::new(bin).args(args).output().with_context(|| format!("run {bin}"))?;
    if !out.status.success() {
        bail!("{bin} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

fn mkfs(img: &Path, inodes: u64) -> Result<()> {
    let out = Command::new("mkfs.ext4")
        .args(["-q", "-F", "-b", "4096", "-m", "0", "-N", &inodes.to_string(), "-E", "lazy_itable_init=0,lazy_journal_init=0,nodiscard"])
        .arg(img)
        .output()
        .context("run mkfs.ext4")?;
    if !out.status.success() {
        bail!("mkfs.ext4 failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

pub fn which(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

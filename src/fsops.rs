use serde_json::{Value, json};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

pub struct OpError {
    status: u16,
    message: String,
}

impl From<io::Error> for OpError {
    fn from(e: io::Error) -> Self {
        let status = match e.raw_os_error() {
            Some(libc::ENOSPC) | Some(libc::EDQUOT) => 507,
            Some(libc::ENOENT) => 404,
            Some(libc::EEXIST) | Some(libc::ENOTEMPTY) => 409,
            Some(libc::EACCES) | Some(libc::EPERM) | Some(libc::EROFS) => 403,
            Some(libc::EISDIR) | Some(libc::ENOTDIR) | Some(libc::EINVAL) | Some(libc::ENAMETOOLONG) | Some(libc::ELOOP) => 400,
            _ => 500,
        };
        let message = match status {
            507 => "disk quota exceeded".to_string(),
            404 => "no such file or directory".to_string(),
            _ => e.to_string(),
        };
        OpError { status, message }
    }
}

fn fail(status: u16, message: impl Into<String>) -> OpError {
    OpError { status, message: message.into() }
}

type R<T> = Result<T, OpError>;

pub fn clean(raw: &[u8]) -> PathBuf {
    let mut out = PathBuf::from("/");
    for c in Path::new(OsStr::from_bytes(raw)).components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

fn arg(s: &str) -> PathBuf {
    clean(s.as_bytes())
}

fn not_root(p: &Path) -> R<()> {
    if p == Path::new("/") {
        return Err(fail(400, "refusing to operate on the root directory"));
    }
    Ok(())
}

fn kind(m: &Metadata) -> &'static str {
    let t = m.file_type();
    if t.is_symlink() {
        "symlink"
    } else if t.is_dir() {
        "dir"
    } else if t.is_file() {
        "file"
    } else {
        "other"
    }
}

fn entry(name: &str, path: &Path, m: &Metadata) -> Value {
    let mut v = json!({
        "name": name,
        "type": kind(m),
        "size": m.len(),
        "mode": format!("{:o}", m.mode() & 0o7777),
        "uid": m.uid(),
        "gid": m.gid(),
        "modified": m.mtime(),
    });
    if m.file_type().is_symlink() {
        v["target"] = json!(std::fs::read_link(path).ok().map(|t| t.to_string_lossy().into_owned()));
    }
    v
}

fn list(p: &Path) -> R<Value> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(p)? {
        let e = e?;
        let path = e.path();
        if let Ok(m) = std::fs::symlink_metadata(&path) {
            out.push(entry(&e.file_name().to_string_lossy(), &path, &m));
        }
    }
    out.sort_by(|a, b| (a["type"] != "dir", a["name"].as_str()).cmp(&(b["type"] != "dir", b["name"].as_str())));
    Ok(json!({ "path": p, "entries": out }))
}

fn stat(p: &Path) -> R<Value> {
    let m = std::fs::symlink_metadata(p)?;
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
    Ok(entry(&name, p, &m))
}

fn read(p: &Path) -> R<Value> {
    let mut f = File::open(p)?;
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(fail(400, "not a regular file"));
    }
    let mut out = io::stdout().lock();
    writeln!(out, "OK {}", m.len())?;
    io::copy(&mut f, &mut out)?;
    out.flush()?;
    Ok(Value::Null)
}

fn write(p: &Path) -> R<Value> {
    not_root(p)?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
        return Err(fail(409, "a directory with this name exists"));
    }
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = p.with_file_name(format!(".{name}.moat-upload"));
    let r = (|| -> R<u64> {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o644).open(&tmp)?;
        let n = io::copy(&mut io::stdin().lock(), &mut f)?;
        f.sync_all()?;
        std::fs::rename(&tmp, p)?;
        Ok(n)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(json!({ "size": r? }))
}

fn mkdir(p: &Path) -> R<Value> {
    std::fs::create_dir_all(p)?;
    Ok(Value::Null)
}

fn rename(from: &Path, to: &Path) -> R<Value> {
    not_root(from)?;
    not_root(to)?;
    std::fs::symlink_metadata(from)?;
    if std::fs::symlink_metadata(to).is_ok() {
        return Err(fail(409, format!("{} already exists", to.display())));
    }
    if to.starts_with(from) {
        return Err(fail(400, "cannot move a directory into itself"));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(from, to)?;
    Ok(Value::Null)
}

fn delete(paths: &[PathBuf]) -> R<Value> {
    for p in paths {
        not_root(p)?;
    }
    let mut n = 0;
    for p in paths {
        match std::fs::symlink_metadata(p) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(p)?,
            Ok(_) => std::fs::remove_file(p)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        }
        n += 1;
    }
    Ok(json!({ "deleted": n }))
}

fn chmod(mode: &str, p: &Path) -> R<Value> {
    let m = u32::from_str_radix(mode, 8).map_err(|_| fail(400, "mode must be octal, e.g. 755"))?;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(m & 0o777))?;
    Ok(Value::Null)
}

enum Format {
    Zip,
    Tar,
    TarGz,
}

fn format_of(p: &Path) -> R<Format> {
    let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if n.ends_with(".zip") {
        Ok(Format::Zip)
    } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
        Ok(Format::TarGz)
    } else if n.ends_with(".tar") {
        Ok(Format::Tar)
    } else {
        Err(fail(400, "supported archives: .zip, .tar, .tar.gz, .tgz"))
    }
}

fn walk(p: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    out.push(p.to_path_buf());
    if std::fs::symlink_metadata(p)?.is_dir() {
        let mut children: Vec<_> = std::fs::read_dir(p)?.filter_map(|e| e.ok().map(|e| e.path())).collect();
        children.sort();
        for c in children {
            walk(&c, out)?;
        }
    }
    Ok(())
}

fn compress(dest: &Path, paths: &[PathBuf]) -> R<Value> {
    not_root(dest)?;
    let fmt = format_of(dest)?;
    if std::fs::symlink_metadata(dest).is_ok() {
        return Err(fail(409, format!("{} already exists", dest.display())));
    }
    let mut files = Vec::new();
    for p in paths {
        not_root(p)?;
        let base = p.parent().unwrap_or(Path::new("/")).to_path_buf();
        let mut all = Vec::new();
        walk(p, &mut all)?;
        files.extend(all.into_iter().filter(|f| f != dest).map(|f| (f.strip_prefix(&base).unwrap_or(&f).to_path_buf(), f)));
    }
    let tmp = dest.with_file_name(format!(".{}.moat-tmp", dest.file_name().unwrap_or_default().to_string_lossy()));
    let r = (|| -> R<u64> {
        let out = OpenOptions::new().write(true).create_new(true).mode(0o644).open(&tmp)?;
        match fmt {
            Format::Zip => {
                let mut z = zip::ZipWriter::new(out);
                for (name, path) in &files {
                    let m = std::fs::symlink_metadata(path)?;
                    let opts = zip::write::SimpleFileOptions::default().unix_permissions(m.mode() & 0o777).large_file(m.len() > u32::MAX as u64);
                    let name = name.to_string_lossy();
                    if m.is_dir() {
                        z.add_directory(name, opts).map_err(zip_err)?;
                    } else if m.is_file() {
                        z.start_file(name, opts).map_err(zip_err)?;
                        io::copy(&mut File::open(path)?, &mut z)?;
                    }
                }
                z.finish().map_err(zip_err)?.sync_all()?;
            }
            Format::Tar | Format::TarGz => {
                let w: Box<dyn Write> = match fmt {
                    Format::TarGz => Box::new(flate2::write::GzEncoder::new(out, flate2::Compression::default())),
                    _ => Box::new(out),
                };
                let mut t = tar::Builder::new(w);
                t.follow_symlinks(false);
                for (name, path) in &files {
                    let m = std::fs::symlink_metadata(path)?;
                    if m.is_dir() {
                        t.append_dir(name, path)?;
                    } else if m.is_file() || m.file_type().is_symlink() {
                        t.append_path_with_name(path, name)?;
                    }
                }
                t.into_inner()?.flush()?;
            }
        }
        std::fs::rename(&tmp, dest)?;
        Ok(std::fs::metadata(dest)?.len())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(json!({ "path": dest, "size": r?, "files": files.len() }))
}

fn zip_err(e: zip::result::ZipError) -> OpError {
    match e {
        zip::result::ZipError::Io(e) => e.into(),
        e => fail(400, format!("zip: {e}")),
    }
}

fn decompress(archive: &Path, dest: &Path) -> R<Value> {
    let fmt = format_of(archive)?;
    let f = File::open(archive)?;
    std::fs::create_dir_all(dest)?;
    let mut n = 0u64;
    let mut skipped = 0u64;
    match fmt {
        Format::Zip => {
            let mut z = zip::ZipArchive::new(f).map_err(zip_err)?;
            for i in 0..z.len() {
                let mut e = z.by_index(i).map_err(zip_err)?;
                let Some(rel) = e.enclosed_name() else {
                    skipped += 1;
                    continue;
                };
                let target = dest.join(clean(rel.as_os_str().as_bytes()).strip_prefix("/").unwrap_or(&rel));
                if e.is_dir() {
                    std::fs::create_dir_all(&target)?;
                    continue;
                }
                if e.is_symlink() {
                    skipped += 1;
                    continue;
                }
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mode = e.unix_mode().map(|m| m & 0o777).filter(|m| *m != 0).unwrap_or(0o644);
                let mut out = OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(&target)?;
                io::copy(&mut e, &mut out)?;
                n += 1;
            }
        }
        Format::Tar | Format::TarGz => {
            let r: Box<dyn Read> = match fmt {
                Format::TarGz => Box::new(flate2::read::GzDecoder::new(f)),
                _ => Box::new(f),
            };
            let mut t = tar::Archive::new(r);
            t.set_preserve_permissions(false);
            t.set_preserve_ownerships(false);
            t.set_unpack_xattrs(false);
            t.set_overwrite(true);
            for e in t.entries()? {
                let mut e = e?;
                let ty = e.header().entry_type();
                if !(ty.is_file() || ty.is_dir() || ty.is_symlink()) {
                    skipped += 1;
                    continue;
                }
                match e.unpack_in(dest) {
                    Ok(true) => n += 1,
                    Ok(false) => skipped += 1,
                    Err(e) if e.raw_os_error().is_none() => skipped += 1,
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }
    Ok(json!({ "path": dest, "extracted": n, "skipped": skipped }))
}

fn glob(p: &[u8], s: &[u8]) -> bool {
    match (p.first(), s.first()) {
        (None, None) => true,
        (Some(b'*'), _) if p.get(1) == Some(&b'*') => {
            let rest = if p.get(2) == Some(&b'/') { &p[3..] } else { &p[2..] };
            (0..=s.len()).any(|i| glob(rest, &s[i..]))
        }
        (Some(b'*'), _) => glob(&p[1..], s) || (!s.is_empty() && s[0] != b'/' && glob(p, &s[1..])),
        (Some(b'?'), Some(c)) if *c != b'/' => glob(&p[1..], &s[1..]),
        (Some(a), Some(b)) if a == b => glob(&p[1..], &s[1..]),
        _ => false,
    }
}

pub fn ignored(rel: &str, is_dir: bool, patterns: &[String]) -> bool {
    let base = rel.rsplit('/').next().unwrap_or(rel);
    let mut hit = false;
    for raw in patterns {
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let (neg, pat) = match raw.strip_prefix('!') {
            Some(p) => (true, p),
            None => (false, raw),
        };
        let dir_only = pat.ends_with('/');
        let pat = pat.trim_end_matches('/');
        if dir_only && !is_dir {
            continue;
        }
        let anchored = pat.contains('/');
        let pat = pat.trim_start_matches('/');
        let m = if anchored { glob(pat.as_bytes(), rel.as_bytes()) } else { glob(pat.as_bytes(), base.as_bytes()) };
        if m {
            hit = !neg;
        }
    }
    hit
}

fn backup(extra: &[String]) -> R<Value> {
    let mut patterns: Vec<String> = std::fs::read_to_string("/.moatignore").map(|s| s.lines().map(str::to_string).collect()).unwrap_or_default();
    patterns.extend(extra.iter().cloned());
    let out = io::BufWriter::with_capacity(256 * 1024, io::stdout().lock());
    let gz = flate2::write::GzEncoder::new(out, flate2::Compression::new(3));
    let mut t = tar::Builder::new(gz);
    t.follow_symlinks(false);
    let mut stack = vec![PathBuf::from("/")];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let path = e.path();
            let rel = path.strip_prefix("/").unwrap_or(&path).to_string_lossy().into_owned();
            let Ok(m) = std::fs::symlink_metadata(&path) else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            if name.ends_with(".moat-upload") || name.ends_with(".moat-tmp") || ignored(&rel, m.is_dir(), &patterns) {
                continue;
            }
            if m.is_dir() {
                t.append_dir(&rel, &path)?;
                stack.push(path);
            } else if m.is_file() || m.file_type().is_symlink() {
                match t.append_path_with_name(&path, &rel) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }
    t.into_inner()?.finish()?.flush()?;
    Ok(Value::Null)
}

fn restore(truncate: bool) -> R<Value> {
    if truncate {
        for e in std::fs::read_dir("/")? {
            let p = e?.path();
            match std::fs::symlink_metadata(&p) {
                Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p)?,
                Ok(_) => std::fs::remove_file(&p)?,
                Err(_) => {}
            }
        }
    }
    let mut t = tar::Archive::new(flate2::read::GzDecoder::new(io::BufReader::with_capacity(256 * 1024, io::stdin().lock())));
    t.set_preserve_permissions(true);
    t.set_preserve_ownerships(false);
    t.set_unpack_xattrs(false);
    t.set_overwrite(true);
    let (mut n, mut skipped) = (0u64, 0u64);
    for e in t.entries()? {
        let mut e = e?;
        let ty = e.header().entry_type();
        if !(ty.is_file() || ty.is_dir() || ty.is_symlink()) {
            skipped += 1;
            continue;
        }
        match e.unpack_in("/") {
            Ok(true) => n += 1,
            Ok(false) => skipped += 1,
            Err(e) if e.raw_os_error().is_none() => skipped += 1,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(json!({ "restored": n, "skipped": skipped }))
}

fn run_op(args: &[String]) -> R<Value> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["list", p] => list(&arg(p)),
        ["stat", p] => stat(&arg(p)),
        ["read", p] => read(&arg(p)),
        ["write", p] => write(&arg(p)),
        ["mkdir", p] => mkdir(&arg(p)),
        ["rename", from, to] => rename(&arg(from), &arg(to)),
        ["delete", paths @ ..] => delete(&paths.iter().map(|p| arg(p)).collect::<Vec<_>>()),
        ["chmod", mode, p] => chmod(mode, &arg(p)),
        ["compress", dest, paths @ ..] if !paths.is_empty() => compress(&arg(dest), &paths.iter().map(|p| arg(p)).collect::<Vec<_>>()),
        ["decompress", archive, dest] => decompress(&arg(archive), &arg(dest)),
        ["backup", ignore @ ..] => backup(&ignore.iter().map(|s| s.to_string()).collect::<Vec<_>>()),
        ["restore", mode] => restore(*mode == "truncate"),
        _ => Err(fail(400, "unknown file operation")),
    }
}

pub fn main(args: Vec<String>) -> i32 {
    let [dir, uid, gid, rest @ ..] = args.as_slice() else {
        eprintln!("{}", json!({ "status": 500, "error": "bad helper arguments" }));
        return 2;
    };
    let (Ok(uid), Ok(gid)) = (uid.parse(), gid.parse()) else {
        eprintln!("{}", json!({ "status": 500, "error": "bad helper uid/gid" }));
        return 2;
    };
    if let Err(e) = crate::jail::confine(Path::new(dir), uid, gid) {
        eprintln!("{}", json!({ "status": 500, "error": format!("{e:#}") }));
        return 2;
    }
    if rest.first().map(String::as_str) == Some("sftp") {
        let read_only = rest.get(1).map(String::as_str) == Some("ro");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        rt.block_on(sftp::serve(read_only));
        return 0;
    }
    match run_op(rest) {
        Ok(v) => {
            if !v.is_null() || !matches!(rest.first().map(String::as_str), Some("read" | "backup")) {
                println!("{v}");
            }
            0
        }
        Err(e) => {
            eprintln!("{}", json!({ "status": e.status, "error": e.message }));
            1
        }
    }
}

mod sftp {
    use super::*;
    use russh_sftp::protocol::{Attrs, Data, File as SFile, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode, Version};
    use russh_sftp::server::StatusReply;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    struct Stdio {
        input: tokio::io::Stdin,
        output: tokio::io::Stdout,
        _done: tokio::sync::oneshot::Sender<()>,
    }

    impl AsyncRead for Stdio {
        fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.input).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for Stdio {
        fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.output).poll_write(cx, buf)
        }
        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.output).poll_flush(cx)
        }
        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.output).poll_shutdown(cx)
        }
    }

    pub async fn serve(read_only: bool) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let stream = Stdio { input: tokio::io::stdin(), output: tokio::io::stdout(), _done: tx };
        russh_sftp::server::run(stream, Sftp { read_only, next: 0, handles: HashMap::new() }).await;
        let _ = rx.await;
    }

    enum Open {
        File { file: std::fs::File, append: bool },
        Dir(Option<Vec<SFile>>),
    }

    struct Sftp {
        read_only: bool,
        next: u64,
        handles: HashMap<Vec<u8>, Open>,
    }

    fn io_err(e: io::Error) -> StatusReply {
        let code = match e.raw_os_error() {
            Some(libc::ENOENT) => StatusCode::NoSuchFile,
            Some(libc::EACCES) | Some(libc::EPERM) => StatusCode::PermissionDenied,
            _ => StatusCode::Failure,
        };
        let msg = match e.raw_os_error() {
            Some(libc::ENOSPC) | Some(libc::EDQUOT) => "disk quota exceeded".to_string(),
            _ => e.to_string(),
        };
        code.with_message(msg)
    }

    fn ok(id: u32) -> Status {
        Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en-US".into() }
    }

    fn path(s: &SftpString) -> PathBuf {
        clean(s.as_bytes())
    }

    fn attrs(m: &Metadata) -> FileAttributes {
        FileAttributes::from(m)
    }

    fn set_times(p: &Path, a: &FileAttributes) -> io::Result<()> {
        if let (Some(at), Some(mt)) = (a.atime, a.mtime) {
            let c = std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
            let ts = [libc::timespec { tv_sec: at as i64, tv_nsec: 0 }, libc::timespec { tv_sec: mt as i64, tv_nsec: 0 }];
            if unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ptr(), 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    impl Sftp {
        fn writable(&self) -> Result<(), StatusReply> {
            if self.read_only {
                return Err(StatusCode::PermissionDenied.with_message("read-only access"));
            }
            Ok(())
        }

        fn add(&mut self, id: u32, h: Open) -> Result<Handle, StatusReply> {
            if self.handles.len() >= 256 {
                return Err(StatusCode::Failure.with_message("too many open handles"));
            }
            self.next += 1;
            let key = self.next.to_string();
            self.handles.insert(key.clone().into_bytes(), h);
            Ok(Handle { id, handle: key.into() })
        }

        fn file(&mut self, h: &SftpHandle) -> Result<(&std::fs::File, bool), StatusReply> {
            match self.handles.get(h.as_bytes()) {
                Some(Open::File { file, append }) => Ok((file, *append)),
                _ => Err(StatusCode::Failure.with_message("invalid handle")),
            }
        }
    }

    impl russh_sftp::server::Handler for Sftp {
        type Error = StatusReply;

        fn unimplemented(&self) -> Self::Error {
            StatusCode::OpUnsupported.into()
        }

        async fn init(&mut self, _version: u32, _ext: HashMap<String, String>) -> Result<Version, Self::Error> {
            Ok(Version::new())
        }

        async fn open(&mut self, id: u32, filename: SftpString, pflags: OpenFlags, a: FileAttributes) -> Result<Handle, Self::Error> {
            let p = path(&filename);
            let writes = pflags.intersects(OpenFlags::WRITE | OpenFlags::APPEND | OpenFlags::CREATE | OpenFlags::TRUNCATE);
            if writes {
                self.writable()?;
            }
            let mut o = OpenOptions::new();
            o.read(pflags.contains(OpenFlags::READ) || !writes)
                .write(writes)
                .create(pflags.contains(OpenFlags::CREATE))
                .truncate(pflags.contains(OpenFlags::TRUNCATE))
                .mode(a.permissions.map(|m| m & 0o777).unwrap_or(0o644));
            if pflags.contains(OpenFlags::EXCLUDE) {
                o.create_new(true);
            }
            let file = o.open(&p).map_err(io_err)?;
            if file.metadata().map(|m| m.is_dir()).unwrap_or(false) {
                return Err(StatusCode::Failure.with_message("is a directory"));
            }
            self.add(id, Open::File { file, append: pflags.contains(OpenFlags::APPEND) })
        }

        async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
            self.handles.remove(handle.as_bytes());
            Ok(ok(id))
        }

        async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, Self::Error> {
            let (f, _) = self.file(&handle)?;
            let mut buf = vec![0u8; len.min(256 * 1024) as usize];
            let n = f.read_at(&mut buf, offset).map_err(io_err)?;
            if n == 0 {
                return Err(StatusCode::Eof.into());
            }
            buf.truncate(n);
            Ok(Data { id, data: buf })
        }

        async fn write(&mut self, id: u32, handle: SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, Self::Error> {
            self.writable()?;
            let (f, append) = self.file(&handle)?;
            let at = if append { f.metadata().map_err(io_err)?.len() } else { offset };
            f.write_all_at(&data, at).map_err(io_err)?;
            Ok(ok(id))
        }

        async fn lstat(&mut self, id: u32, p: SftpString) -> Result<Attrs, Self::Error> {
            let m = std::fs::symlink_metadata(path(&p)).map_err(io_err)?;
            Ok(Attrs { id, attrs: attrs(&m) })
        }

        async fn stat(&mut self, id: u32, p: SftpString) -> Result<Attrs, Self::Error> {
            let m = std::fs::metadata(path(&p)).map_err(io_err)?;
            Ok(Attrs { id, attrs: attrs(&m) })
        }

        async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, Self::Error> {
            let (f, _) = self.file(&handle)?;
            let m = f.metadata().map_err(io_err)?;
            Ok(Attrs { id, attrs: attrs(&m) })
        }

        async fn setstat(&mut self, id: u32, p: SftpString, a: FileAttributes) -> Result<Status, Self::Error> {
            self.writable()?;
            let p = path(&p);
            if let Some(m) = a.permissions {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(m & 0o777)).map_err(io_err)?;
            }
            if let Some(size) = a.size {
                OpenOptions::new().write(true).open(&p).and_then(|f| f.set_len(size)).map_err(io_err)?;
            }
            set_times(&p, &a).map_err(io_err)?;
            Ok(ok(id))
        }

        async fn fsetstat(&mut self, id: u32, handle: SftpHandle, a: FileAttributes) -> Result<Status, Self::Error> {
            self.writable()?;
            let (f, _) = self.file(&handle)?;
            if let Some(m) = a.permissions {
                f.set_permissions(std::fs::Permissions::from_mode(m & 0o777)).map_err(io_err)?;
            }
            if let Some(size) = a.size {
                f.set_len(size).map_err(io_err)?;
            }
            if let (Some(at), Some(mt)) = (a.atime, a.mtime) {
                let t = |s: u32| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s as u64);
                f.set_times(std::fs::FileTimes::new().set_accessed(t(at)).set_modified(t(mt))).map_err(io_err)?;
            }
            Ok(ok(id))
        }

        async fn opendir(&mut self, id: u32, p: SftpString) -> Result<Handle, Self::Error> {
            let p = path(&p);
            let mut files = Vec::new();
            for e in std::fs::read_dir(&p).map_err(io_err)? {
                let e = e.map_err(io_err)?;
                if let Ok(m) = std::fs::symlink_metadata(e.path()) {
                    files.push(SFile::new(e.file_name().to_string_lossy().into_owned(), attrs(&m)));
                }
            }
            self.add(id, Open::Dir(Some(files)))
        }

        async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
            match self.handles.get_mut(handle.as_bytes()) {
                Some(Open::Dir(files)) => match files.take() {
                    Some(files) if !files.is_empty() => Ok(Name { id, files }),
                    _ => Err(StatusCode::Eof.into()),
                },
                _ => Err(StatusCode::Failure.with_message("invalid handle")),
            }
        }

        async fn remove(&mut self, id: u32, p: SftpString) -> Result<Status, Self::Error> {
            self.writable()?;
            std::fs::remove_file(path(&p)).map_err(io_err)?;
            Ok(ok(id))
        }

        async fn mkdir(&mut self, id: u32, p: SftpString, _a: FileAttributes) -> Result<Status, Self::Error> {
            self.writable()?;
            std::fs::create_dir(path(&p)).map_err(io_err)?;
            Ok(ok(id))
        }

        async fn rmdir(&mut self, id: u32, p: SftpString) -> Result<Status, Self::Error> {
            self.writable()?;
            let p = path(&p);
            if p == Path::new("/") {
                return Err(StatusCode::PermissionDenied.into());
            }
            std::fs::remove_dir(p).map_err(io_err)?;
            Ok(ok(id))
        }

        async fn realpath(&mut self, id: u32, p: SftpString) -> Result<Name, Self::Error> {
            let p = path(&p);
            Ok(Name { id, files: vec![SFile::dummy(p.to_string_lossy().into_owned())] })
        }

        async fn rename(&mut self, id: u32, from: SftpString, to: SftpString) -> Result<Status, Self::Error> {
            self.writable()?;
            let (from, to) = (path(&from), path(&to));
            if from == Path::new("/") || to == Path::new("/") {
                return Err(StatusCode::PermissionDenied.into());
            }
            if std::fs::symlink_metadata(&to).is_ok() {
                return Err(StatusCode::Failure.with_message("target exists"));
            }
            std::fs::rename(from, to).map_err(io_err)?;
            Ok(ok(id))
        }

        async fn readlink(&mut self, id: u32, p: SftpString) -> Result<Name, Self::Error> {
            let t = std::fs::read_link(path(&p)).map_err(io_err)?;
            Ok(Name { id, files: vec![SFile::dummy(t.to_string_lossy().into_owned())] })
        }

        async fn symlink(&mut self, id: u32, target: SftpString, link: SftpString) -> Result<Status, Self::Error> {
            self.writable()?;
            std::os::unix::fs::symlink(OsStr::from_bytes(target.as_bytes()), path(&link)).map_err(io_err)?;
            Ok(ok(id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::clean;
    use std::path::Path;

    #[test]
    fn ignore_patterns() {
        let p: Vec<String> = ["logs/", "*.log", "/cache", "!keep.log", "world/**/region"].iter().map(|s| s.to_string()).collect();
        assert!(super::ignored("logs", true, &p));
        assert!(!super::ignored("logs", false, &p));
        assert!(super::ignored("plugins/a/debug.log", false, &p));
        assert!(!super::ignored("keep.log", false, &p));
        assert!(super::ignored("cache", true, &p));
        assert!(!super::ignored("plugins/cache", true, &p));
        assert!(super::ignored("world/dim/x/region", true, &p));
        assert!(!super::ignored("server.jar", false, &p));
    }

    #[test]
    fn clean_stays_under_root() {
        assert_eq!(clean(b"../../etc/passwd"), Path::new("/etc/passwd"));
        assert_eq!(clean(b"/a/./b/../c"), Path::new("/a/c"));
        assert_eq!(clean(b"/../.."), Path::new("/"));
        assert_eq!(clean(b""), Path::new("/"));
        assert_eq!(clean(b"a//b/"), Path::new("/a/b"));
    }
}

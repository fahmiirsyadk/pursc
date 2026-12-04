//! Node's `fs`: the synchronous functions, the asynchronous ones, `Stats`, and the file streams. A Stats value is a
//! buffer of fourteen little-endian f64s in Node's field order (dev, ino, mode, nlink, uid, gid, rdev, size, blksize,
//! blocks, atimeMs, mtimeMs, ctimeMs, birthtimeMs), so every accessor is one read.
//!
//! An operation is a `Job`: plain Rust data, built on the program's thread from the arguments and handed to `run`,
//! which is the only place the file system is touched. The synchronous foreigns run their job where they are called;
//! the asynchronous ones run it on the runtime's blocking pool and call back on the event loop, as Node's do, so a
//! slow file never holds the loop. No PureScript value crosses a thread: arguments are copied into the job, and the
//! result is built into a cell after the job returns, on the program's thread. A failure is an `Error` the
//! synchronous foreign throws and the asynchronous one passes to its callback.
use super::*;
use crate::buffer::{data, data_mut, decode, encode, encoding, int_of, new_buf, num, Enc};
use std::ffi::{CString, OsString};
use std::fs::{self, Metadata, OpenOptions};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Sender};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

unsafe fn field(r: u64, label: u64) -> Option<u64> {
    let p = r as *mut u64;
    (0..fields(p) / 2).map(|i| 1 + 2 * i).find(|&k| *p.add(k) == label).map(|k| *p.add(k + 1))
}

unsafe fn flag(r: u64, label: u64) -> bool { field(r, label).is_some_and(|v| v == TRUE) }

/// The bytes a write stores: a string in the `encoding` option (UTF-8 by default), or a buffer as it is.
unsafe fn payload(v: u64, opts: u64) -> Vec<u8> {
    if v & 1 == 1 || matches!(tag(v as *mut u64), STR | WSTR) {
        let enc = field(opts, label::ENCODING).map_or(encoding(b"utf8"), |e| encoding(&utf8(e)));
        encode(&utf8(v), enc)
    } else {
        data(v).to_vec()
    }
}

/// Node's message for a failed call: the code and description of the errno, the syscall and the path.
fn io_msg(e: std::io::Error, syscall: &str, path: &[u8]) -> String {
    let (code, text) = match e.raw_os_error() {
        Some(1) => ("EPERM", "operation not permitted"),
        Some(2) => ("ENOENT", "no such file or directory"),
        Some(13) => ("EACCES", "permission denied"),
        Some(17) => ("EEXIST", "file already exists"),
        Some(18) => ("EXDEV", "cross-device link not permitted"),
        Some(20) => ("ENOTDIR", "not a directory"),
        Some(21) => ("EISDIR", "illegal operation on a directory"),
        Some(22) => ("EINVAL", "invalid argument"),
        Some(24) => ("EMFILE", "too many open files"),
        Some(28) => ("ENOSPC", "no space left on device"),
        Some(30) => ("EROFS", "read-only file system"),
        Some(39) => ("ENOTEMPTY", "directory not empty"),
        Some(40) => ("ELOOP", "too many symbolic links encountered"),
        _ => ("EIO", "i/o error"),
    };
    let p = String::from_utf8_lossy(path);
    if p.is_empty() { format!("{code}: {text}, {syscall}") } else { format!("{code}: {text}, {syscall} '{p}'") }
}

fn fail<T>(e: std::io::Error, syscall: &str, path: &[u8]) -> Result<T, String> { Err(io_msg(e, syscall, path)) }

/// One file system operation, as plain data: it is what a blocking thread runs.
enum Job {
    ReadFile(Vec<u8>, Option<Enc>),
    WriteFile(Vec<u8>, Vec<u8>),
    AppendFile(Vec<u8>, Vec<u8>),
    Exists(Vec<u8>),
    Stat(Vec<u8>, bool),
    Mkdir(Vec<u8>, bool),
    Readdir(Vec<u8>),
    Unlink(Vec<u8>),
    Rename(Vec<u8>, Vec<u8>),
    Rmdir(Vec<u8>),
    Rm(Vec<u8>, bool, bool),
    CopyFile(Vec<u8>, Vec<u8>, i64),
    Truncate(Vec<u8>, i64),
    Chmod(Vec<u8>, Vec<u8>),
    Access(Vec<u8>, i64),
    Mkdtemp(Vec<u8>, Enc),
    Open(Vec<u8>, Vec<u8>, Option<i64>),
    Read(i32, usize, Option<i64>),
    Write(i32, Vec<u8>, Option<i64>),
    Fsync(i32),
    Close(i32),
    Link(Vec<u8>, Vec<u8>),
    Symlink(Vec<u8>, Vec<u8>),
    Readlink(Vec<u8>),
    Realpath(Vec<u8>),
    Chown(Vec<u8>, i64, i64),
    Utimes(Vec<u8>, i64, i64),
}

/// What an operation gives back, before it becomes a cell.
pub(crate) enum Out {
    Unit,
    Bool(bool),
    Int(i64),
    Text(Vec<u8>),
    Buf(Vec<u8>),
    Names(Vec<Vec<u8>>),
    Stats(Vec<u8>),
}

pub(crate) fn path_of(p: &[u8]) -> PathBuf { unsafe { OsString::from_encoded_bytes_unchecked(p.to_vec()) }.into() }

fn cpath_of(p: &[u8]) -> Result<CString, String> { CString::new(p.to_vec()).map_err(|_| "path contains a NUL byte".to_string()) }

fn open_flags(flags: &[u8]) -> Result<i32, String> {
    use libc::{O_APPEND, O_CREAT, O_EXCL, O_RDONLY, O_RDWR, O_SYNC, O_TRUNC, O_WRONLY};
    Ok(match flags {
        b"r" => O_RDONLY,
        b"rs" | b"sr" => O_RDONLY | O_SYNC,
        b"r+" => O_RDWR,
        b"rs+" | b"sr+" => O_RDWR | O_SYNC,
        b"w" => O_WRONLY | O_CREAT | O_TRUNC,
        b"wx" | b"xw" => O_WRONLY | O_CREAT | O_TRUNC | O_EXCL,
        b"w+" => O_RDWR | O_CREAT | O_TRUNC,
        b"wx+" | b"xw+" => O_RDWR | O_CREAT | O_TRUNC | O_EXCL,
        b"a" | b"as" | b"sa" => O_WRONLY | O_CREAT | O_APPEND,
        b"ax" | b"xa" => O_WRONLY | O_CREAT | O_APPEND | O_EXCL,
        b"a+" | b"as+" | b"sa+" => O_RDWR | O_CREAT | O_APPEND,
        b"ax+" | b"xa+" => O_RDWR | O_CREAT | O_APPEND | O_EXCL,
        _ => return Err(format!("Unknown file open flag: {}", String::from_utf8_lossy(flags))),
    })
}

fn stats_bytes(m: &Metadata) -> Vec<u8> {
    let ms = |s: i64, ns: i64| s as f64 * 1e3 + ns as f64 / 1e6;
    let birth = m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(ms(m.ctime(), m.ctime_nsec()), |d| d.as_secs_f64() * 1e3);
    let fields = [
        m.dev() as f64,
        m.ino() as f64,
        m.mode() as f64,
        m.nlink() as f64,
        m.uid() as f64,
        m.gid() as f64,
        m.rdev() as f64,
        m.size() as f64,
        m.blksize() as f64,
        m.blocks() as f64,
        ms(m.atime(), m.atime_nsec()),
        ms(m.mtime(), m.mtime_nsec()),
        ms(m.ctime(), m.ctime_nsec()),
        birth,
    ];
    fields.iter().flat_map(|f| f.to_le_bytes()).collect()
}

fn read_at(fd: i32, len: usize, pos: Option<i64>) -> Result<Out, String> {
    let mut buf = vec![0u8; len];
    let n = match pos {
        Some(p) => unsafe { libc::pread(fd, buf.as_mut_ptr() as *mut libc::c_void, len, p as libc::off_t) },
        None => unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, len) },
    };
    if n < 0 { return Err(io_msg(std::io::Error::last_os_error(), "read", &[])) }
    buf.truncate(n as usize);
    Ok(Out::Buf(buf))
}

fn write_at(fd: i32, bytes: &[u8], pos: Option<i64>) -> Result<Out, String> {
    let n = match pos {
        Some(p) => unsafe { libc::pwrite(fd, bytes.as_ptr() as *const libc::c_void, bytes.len(), p as libc::off_t) },
        None => unsafe { libc::write(fd, bytes.as_ptr() as *const libc::c_void, bytes.len()) },
    };
    if n < 0 { Err(io_msg(std::io::Error::last_os_error(), "write", &[])) } else { Ok(Out::Int(n as i64)) }
}

fn syscall_ok(ok: bool, syscall: &str, path: &[u8]) -> Result<Out, String> {
    if ok { Ok(Out::Unit) } else { fail(std::io::Error::last_os_error(), syscall, path) }
}

/// Runs a job. This is the only place a file system call is made.
fn run(job: Job) -> Result<Out, String> {
    match job {
        Job::ReadFile(p, enc) => {
            let b = fs::read(path_of(&p)).map_err(|e| io_msg(e, "open", &p))?;
            Ok(match enc { Some(e) => Out::Text(decode(&b, e)), None => Out::Buf(b) })
        }
        Job::WriteFile(p, b) => fs::write(path_of(&p), b).map(|_| Out::Unit).map_err(|e| io_msg(e, "open", &p)),
        Job::AppendFile(p, b) => {
            use std::io::Write;
            OpenOptions::new().append(true).create(true).open(path_of(&p)).and_then(|mut f| f.write_all(&b)).map(|_| Out::Unit).map_err(|e| io_msg(e, "open", &p))
        }
        Job::Exists(p) => Ok(Out::Bool(fs::metadata(path_of(&p)).is_ok())),
        Job::Stat(p, follow) => {
            let m = if follow { fs::metadata(path_of(&p)) } else { fs::symlink_metadata(path_of(&p)) };
            m.map(|m| Out::Stats(stats_bytes(&m))).map_err(|e| io_msg(e, if follow { "stat" } else { "lstat" }, &p))
        }
        Job::Mkdir(p, recursive) => {
            let r = if recursive { fs::create_dir_all(path_of(&p)) } else { fs::create_dir(path_of(&p)) };
            r.map(|_| Out::Unit).map_err(|e| io_msg(e, "mkdir", &p))
        }
        Job::Readdir(p) => {
            let dir = fs::read_dir(path_of(&p)).map_err(|e| io_msg(e, "scandir", &p))?;
            let mut names = Vec::new();
            for e in dir { names.push(e.map_err(|e| io_msg(e, "scandir", &p))?.file_name().into_encoded_bytes()) }
            names.sort();
            Ok(Out::Names(names))
        }
        Job::Unlink(p) => fs::remove_file(path_of(&p)).map(|_| Out::Unit).map_err(|e| io_msg(e, "unlink", &p)),
        Job::Rename(from, to) => fs::rename(path_of(&from), path_of(&to)).map(|_| Out::Unit).map_err(|e| io_msg(e, "rename", &from)),
        Job::Rmdir(p) => fs::remove_dir(path_of(&p)).map(|_| Out::Unit).map_err(|e| io_msg(e, "rmdir", &p)),
        Job::Rm(p, force, recursive) => {
            let r = match fs::symlink_metadata(path_of(&p)) {
                Ok(m) if m.is_dir() && recursive => fs::remove_dir_all(path_of(&p)),
                Ok(m) if m.is_dir() => fs::remove_dir(path_of(&p)),
                Ok(_) => fs::remove_file(path_of(&p)),
                Err(e) => Err(e),
            };
            match r {
                Err(e) if !(force && e.kind() == std::io::ErrorKind::NotFound) => fail(e, "rm", &p),
                _ => Ok(Out::Unit),
            }
        }
        Job::CopyFile(from, to, mode) => {
            if mode & 1 != 0 && fs::metadata(path_of(&to)).is_ok() {
                return Err(format!("EEXIST: file already exists, copyfile '{}'", String::from_utf8_lossy(&to)))
            }
            fs::copy(path_of(&from), path_of(&to)).map(|_| Out::Unit).map_err(|e| io_msg(e, "copyfile", &from))
        }
        Job::Truncate(p, len) => {
            OpenOptions::new().write(true).open(path_of(&p)).and_then(|f| f.set_len(len.max(0) as u64)).map(|_| Out::Unit).map_err(|e| io_msg(e, "open", &p))
        }
        Job::Chmod(p, mode) => {
            let bits = u32::from_str_radix(&String::from_utf8_lossy(&mode), 8).map_err(|_| "invalid mode".to_string())?;
            fs::set_permissions(path_of(&p), fs::Permissions::from_mode(bits)).map(|_| Out::Unit).map_err(|e| io_msg(e, "chmod", &p))
        }
        Job::Access(p, mode) => {
            let c = cpath_of(&p)?;
            if unsafe { libc::access(c.as_ptr(), mode as i32) } == 0 { Ok(Out::Int(0)) } else { fail(std::io::Error::last_os_error(), "access", &p) }
        }
        Job::Mkdtemp(prefix, enc) => {
            let mut name = prefix.clone();
            name.extend_from_slice(b"XXXXXX\0");
            if unsafe { libc::mkdtemp(name.as_mut_ptr() as *mut libc::c_char) }.is_null() {
                return fail(std::io::Error::last_os_error(), "mkdtemp", &prefix)
            }
            name.pop();
            Ok(Out::Text(decode(&name, enc)))
        }
        Job::Open(p, flags, mode) => {
            let c = cpath_of(&p)?;
            let fd = unsafe { libc::open(c.as_ptr(), open_flags(&flags)?, mode.unwrap_or(0o666) as libc::mode_t) };
            if fd < 0 { fail(std::io::Error::last_os_error(), "open", &p) } else { Ok(Out::Int(fd as i64)) }
        }
        Job::Read(fd, len, pos) => read_at(fd, len, pos),
        Job::Write(fd, bytes, pos) => write_at(fd, &bytes, pos),
        Job::Fsync(fd) => syscall_ok(unsafe { libc::fsync(fd) } == 0, "fsync", &[]),
        Job::Close(fd) => syscall_ok(unsafe { libc::close(fd) } == 0, "close", &[]),
        Job::Link(src, dst) => fs::hard_link(path_of(&src), path_of(&dst)).map(|_| Out::Unit).map_err(|e| io_msg(e, "link", &src)),
        Job::Symlink(src, dst) => std::os::unix::fs::symlink(path_of(&src), path_of(&dst)).map(|_| Out::Unit).map_err(|e| io_msg(e, "symlink", &dst)),
        Job::Readlink(p) => fs::read_link(path_of(&p)).map(|t| Out::Text(t.into_os_string().into_encoded_bytes())).map_err(|e| io_msg(e, "readlink", &p)),
        Job::Realpath(p) => fs::canonicalize(path_of(&p)).map(|t| Out::Text(t.into_os_string().into_encoded_bytes())).map_err(|e| io_msg(e, "realpath", &p)),
        Job::Chown(p, uid, gid) => {
            let c = cpath_of(&p)?;
            syscall_ok(unsafe { libc::chown(c.as_ptr(), uid as libc::uid_t, gid as libc::gid_t) } == 0, "chown", &p)
        }
        Job::Utimes(p, atime, mtime) => {
            let c = cpath_of(&p)?;
            let times = [libc::timeval { tv_sec: atime as libc::time_t, tv_usec: 0 }, libc::timeval { tv_sec: mtime as libc::time_t, tv_usec: 0 }];
            syscall_ok(unsafe { libc::utimes(c.as_ptr(), times.as_ptr()) } == 0, "utime", &p)
        }
    }
}

/// The cell a result becomes. It runs on the program's thread, which is the only thread that allocates.
pub(crate) unsafe fn out_cell(o: Out) -> u64 {
    match o {
        Out::Unit => UNIT,
        Out::Bool(b) => if b { TRUE } else { FALSE },
        Out::Int(n) => imm(n),
        Out::Text(t) => new_str(&[&t]),
        Out::Buf(b) => new_buf(&[&b]),
        Out::Stats(b) => new_buf(&[&b]),
        Out::Names(names) => {
            let arr = rt_alloc(ARR, 1 + names.len() as u64);
            *arr.add(1) = names.len() as u64;
            for (i, n) in names.iter().enumerate() { *arr.add(2 + i) = new_str(&[n]) }
            arr as u64
        }
    }
}

/// Runs a job for a synchronous foreign: its value, or the error thrown.
unsafe fn sync(job: Job) -> u64 {
    match run(job) {
        Ok(o) => out_cell(o),
        Err(m) => throw(&m),
    }
}

/// `(offset, length)` clamped to `buf`'s bounds.
unsafe fn span_bounds(buf: u64, off: u64, len: u64) -> (usize, usize) {
    let d = data(buf);
    let off = (int_of(off).max(0) as usize).min(d.len());
    let len = (int_of(len).max(0) as usize).min(d.len() - off);
    (off, len)
}

/// The buffer bytes a `read` fills or a `write` drains: `length` bytes from `offset`, clamped to the buffer.
unsafe fn span<'a>(buf: u64, off: u64, len: u64) -> &'a mut [u8] {
    let (off, len) = span_bounds(buf, off, len);
    &mut data_mut(buf)[off..off + len]
}

/// Copies a read's bytes into the caller's buffer at `off` and gives the count, as `read` does.
unsafe fn fill(buf: u64, off: usize, o: Out) -> u64 {
    match o {
        Out::Buf(b) => {
            let d = data_mut(buf);
            let off = off.min(d.len());
            let n = b.len().min(d.len() - off);
            d[off..off + n].copy_from_slice(&b[..n]);
            imm(n as i64)
        }
        _ => unreachable!("read result"),
    }
}

unsafe fn fd_of(v: u64) -> i32 { int_of(v) as i32 }

unsafe fn pos_of(v: u64) -> Option<i64> { if v == NULLISH { None } else { Some(int_of(v)) } }

unsafe fn enc_of(opts: u64) -> Option<Enc> { field(opts, label::ENCODING).map(|e| encoding(&utf8(e))) }

/// A finished job, waiting for the event loop to turn it into cells and call its callback.
struct Done {
    out: Result<Out, String>,
    cb: u64,
    buf: u64,
    off: usize,
    /// Arguments the callback takes after the error: one for a `Callback`, none for `access`'s `Nullable Error`.
    arity: u8,
}

static mut QUEUE: Option<Sender<(Job, u64, u64, usize, u8)>> = None;
static mut RESULTS_RX: Option<tokio::sync::mpsc::UnboundedReceiver<Done>> = None;
static mut OUTSTANDING: usize = 0;
static mut DISPATCHING: bool = false;

/// Runs `job` off the program's thread, then calls `cb` with its value, or with the error it failed with. A `read`
/// names the buffer it fills in `buf` at `off`, and `arity` is the number of arguments the callback takes after the error.
/// Jobs run one at a time in the order they were issued, so their callbacks come back in that order and a program's
/// output is the same on every run.
unsafe fn queue(job: Job, cb: u64, buf: u64, off: usize, arity: u8) {
    match QUEUE {
        Some(ref tx) => {
            if !DISPATCHING {
                DISPATCHING = true;
                let rx = RESULTS_RX.take().expect("the job queue");
                spawn(dispatch(rx));
            }
            inc(cb);
            if buf != 0 { inc(buf) }
            OUTSTANDING += 1;
            let _ = tx.send((job, cb, buf, off, arity));
        }
        None => {
            let (tx, rx) = channel::<(Job, u64, u64, usize, u8)>();
            let (rtx, rrx) = unbounded_channel::<Done>();
            QUEUE = Some(tx);
            RESULTS_RX = Some(rrx);
            std::thread::spawn(move || worker(rx, rtx));
            queue(job, cb, buf, off, arity);
        }
    }
}

/// The thread that runs the jobs. It holds no PureScript value: a callback is only carried, never touched.
fn worker(rx: std::sync::mpsc::Receiver<(Job, u64, u64, usize, u8)>, tx: UnboundedSender<Done>) {
    for (job, cb, buf, off, arity) in rx {
        if tx.send(Done { out: run(job), cb, buf, off, arity }).is_err() { return }
    }
}

/// Turns finished jobs into cells and calls their callbacks, on the program's thread, until none are left.
async fn dispatch(mut rx: tokio::sync::mpsc::UnboundedReceiver<Done>) {
    while let Some(d) = rx.recv().await {
        unsafe {
            OUTSTANDING -= 1;
            let (e, v) = match d.out {
                Ok(o) if d.buf != 0 => { let n = fill(d.buf, d.off, o); dec(d.buf); (NULLISH, n) }
                Ok(o) => (NULLISH, out_cell(o)),
                Err(m) => { if d.buf != 0 { dec(d.buf) } (err_cell(&m), NULLISH) }
            };
            let applied = if d.arity == 1 { rt_apply(d.cb, e) } else { rt_apply(rt_apply(d.cb, e), v) };
            dec(rt_apply(applied, UNIT));
            if OUTSTANDING == 0 {
                DISPATCHING = false;
                RESULTS_RX = Some(rx);
                return
            }
        }
    }
}

crate::effect_fn!(rt_fs_read_file, read_file_code(p, opts) { sync(Job::ReadFile(utf8(p).to_vec(), enc_of(opts))) });

crate::effect_fn!(rt_fs_write_file, write_file_code(p, v, opts) { sync(Job::WriteFile(utf8(p).to_vec(), payload(v, opts))) });

crate::effect_fn!(rt_fs_append_file, append_file_code(p, v, opts) { sync(Job::AppendFile(utf8(p).to_vec(), payload(v, opts))) });

crate::effect_fn!(rt_fs_exists, exists_code(p) { sync(Job::Exists(utf8(p).to_vec())) });

crate::effect_fn!(rt_fs_stat, stat_code(p) { sync(Job::Stat(utf8(p).to_vec(), true)) });

crate::effect_fn!(rt_fs_lstat, lstat_code(p) { sync(Job::Stat(utf8(p).to_vec(), false)) });

crate::effect_fn!(rt_fs_mkdir, mkdir_code(p, opts) { sync(Job::Mkdir(utf8(p).to_vec(), flag(opts, label::RECURSIVE))) });

crate::effect_fn!(rt_fs_readdir, readdir_code(p) { sync(Job::Readdir(utf8(p).to_vec())) });

crate::effect_fn!(rt_fs_unlink, unlink_code(p) { sync(Job::Unlink(utf8(p).to_vec())) });

crate::effect_fn!(rt_fs_rename, rename_code(from, to) { sync(Job::Rename(utf8(from).to_vec(), utf8(to).to_vec())) });

crate::effect_fn!(rt_fs_rmdir, rmdir_code(p, _opts) { sync(Job::Rmdir(utf8(p).to_vec())) });

crate::effect_fn!(rt_fs_rm, rm_code(p, opts) { sync(Job::Rm(utf8(p).to_vec(), flag(opts, label::FORCE), flag(opts, label::RECURSIVE))) });

crate::effect_fn!(rt_fs_copy_file, copy_file_code(from, to, mode) { sync(Job::CopyFile(utf8(from).to_vec(), utf8(to).to_vec(), int_of(mode))) });

crate::effect_fn!(rt_fs_truncate, truncate_code(p, len) { sync(Job::Truncate(utf8(p).to_vec(), int_of(len))) });

crate::effect_fn!(rt_fs_chmod, chmod_code(p, mode) { sync(Job::Chmod(utf8(p).to_vec(), utf8(mode).to_vec())) });

crate::effect_fn!(rt_fs_access, access_code(p, mode) { sync(Job::Access(utf8(p).to_vec(), int_of(mode))) });

crate::effect_fn!(rt_fs_mkdtemp, mkdtemp_code(prefix, enc) { sync(Job::Mkdtemp(utf8(prefix).to_vec(), encoding(&utf8(enc)))) });

crate::effect_fn!(rt_fs_open, open_code(p, flags, mode) { sync(Job::Open(utf8(p).to_vec(), utf8(flags).to_vec(), pos_of(mode))) });

crate::effect_fn!(rt_fs_read, read_code(fd, buf, off, len, pos) {
    let (off, len) = span_bounds(buf, off, len);
    match run(Job::Read(fd_of(fd), len, pos_of(pos))) { Ok(o) => fill(buf, off, o), Err(m) => throw(&m) }
});

crate::effect_fn!(rt_fs_write, write_code(fd, buf, off, len, pos) {
    let bytes = span(buf, off, len).to_vec();
    sync(Job::Write(fd_of(fd), bytes, pos_of(pos)))
});

crate::effect_fn!(rt_fs_fsync, fsync_code(fd) { sync(Job::Fsync(fd_of(fd))) });

crate::effect_fn!(rt_fs_close, close_code(fd) { sync(Job::Close(fd_of(fd))) });

crate::effect_fn!(rt_fs_link, link_code(src, dst) { sync(Job::Link(utf8(src).to_vec(), utf8(dst).to_vec())) });

crate::effect_fn!(rt_fs_symlink, symlink_code(src, dst, _ty) { sync(Job::Symlink(utf8(src).to_vec(), utf8(dst).to_vec())) });

crate::effect_fn!(rt_fs_readlink, readlink_code(p) { sync(Job::Readlink(utf8(p).to_vec())) });

crate::effect_fn!(rt_fs_realpath, realpath_code(p, _cache) { sync(Job::Realpath(utf8(p).to_vec())) });

crate::effect_fn!(rt_fs_chown, chown_code(p, uid, gid) { sync(Job::Chown(utf8(p).to_vec(), int_of(uid), int_of(gid))) });

crate::effect_fn!(rt_fs_utimes, utimes_code(p, atime, mtime) { sync(Job::Utimes(utf8(p).to_vec(), int_of(atime), int_of(mtime))) });

crate::effect_fn!(rt_fs_async_read_file, async_read_file_code(p, opts, cb) {
    queue(Job::ReadFile(utf8(p).to_vec(), enc_of(opts)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_write_file, async_write_file_code(p, v, opts, cb) {
    queue(Job::WriteFile(utf8(p).to_vec(), payload(v, opts)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_append_file, async_append_file_code(p, v, opts, cb) {
    queue(Job::AppendFile(utf8(p).to_vec(), payload(v, opts)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_access, async_access_code(p, mode, cb) {
    queue(Job::Access(utf8(p).to_vec(), int_of(mode)), cb, 0, 0, 1);
    UNIT
});

crate::effect_fn!(rt_fs_async_copy_file, async_copy_file_code(from, to, mode, cb) {
    queue(Job::CopyFile(utf8(from).to_vec(), utf8(to).to_vec(), int_of(mode)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_mkdtemp, async_mkdtemp_code(prefix, enc, cb) {
    queue(Job::Mkdtemp(utf8(prefix).to_vec(), encoding(&utf8(enc))), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_rename, async_rename_code(from, to, cb) {
    queue(Job::Rename(utf8(from).to_vec(), utf8(to).to_vec()), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_truncate, async_truncate_code(p, len, cb) {
    queue(Job::Truncate(utf8(p).to_vec(), int_of(len)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_chown, async_chown_code(p, uid, gid, cb) {
    queue(Job::Chown(utf8(p).to_vec(), int_of(uid), int_of(gid)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_chmod, async_chmod_code(p, mode, cb) {
    queue(Job::Chmod(utf8(p).to_vec(), utf8(mode).to_vec()), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_stat, async_stat_code(p, cb) {
    queue(Job::Stat(utf8(p).to_vec(), true), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_lstat, async_lstat_code(p, cb) {
    queue(Job::Stat(utf8(p).to_vec(), false), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_link, async_link_code(src, dst, cb) {
    queue(Job::Link(utf8(src).to_vec(), utf8(dst).to_vec()), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_symlink, async_symlink_code(src, dst, _ty, cb) {
    queue(Job::Symlink(utf8(src).to_vec(), utf8(dst).to_vec()), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_readlink, async_readlink_code(p, cb) {
    queue(Job::Readlink(utf8(p).to_vec()), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_realpath, async_realpath_code(p, _cache, cb) {
    queue(Job::Realpath(utf8(p).to_vec()), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_unlink, async_unlink_code(p, cb) {
    queue(Job::Unlink(utf8(p).to_vec()), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_rmdir, async_rmdir_code(p, _opts, cb) {
    queue(Job::Rmdir(utf8(p).to_vec()), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_rm, async_rm_code(p, opts, cb) {
    queue(Job::Rm(utf8(p).to_vec(), flag(opts, label::FORCE), flag(opts, label::RECURSIVE)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_mkdir, async_mkdir_code(p, opts, cb) {
    queue(Job::Mkdir(utf8(p).to_vec(), flag(opts, label::RECURSIVE)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_readdir, async_readdir_code(p, cb) {
    queue(Job::Readdir(utf8(p).to_vec()), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_utimes, async_utimes_code(p, atime, mtime, cb) {
    queue(Job::Utimes(utf8(p).to_vec(), int_of(atime), int_of(mtime)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_open, async_open_code(p, flags, mode, cb) {
    queue(Job::Open(utf8(p).to_vec(), utf8(flags).to_vec(), pos_of(mode)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_write, async_write_code(fd, buf, off, len, pos, cb) {
    queue(Job::Write(fd_of(fd), span(buf, off, len).to_vec(), pos_of(pos)), cb, 0, 0, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_read, async_read_code(fd, buf, off, len, pos, cb) {
    let (off, len) = span_bounds(buf, off, len);
    queue(Job::Read(fd_of(fd), len, pos_of(pos)), cb, buf, off, 2);
    UNIT
});

crate::effect_fn!(rt_fs_async_close, async_close_code(fd, cb) {
    queue(Job::Close(fd_of(fd)), cb, 0, 0, 2);
    UNIT
});

/// The error a callback receives: an `Error` cell, so `Data.Nullable.toMaybe` sees `Just err` and `message` reads it.
unsafe fn err_cell(msg: &str) -> u64 {
    let p = rt_alloc(ERR, 1);
    *p.add(1) = new_str(&[msg.as_bytes()]);
    p as u64
}

unsafe fn cpath(p: &[u8]) -> CString { CString::new(p.to_vec()).unwrap_or_else(|_| throw("path contains a NUL byte")) }

/// A file stream: an emitter cell (see `stream`) whose kind is 1 for reading and 2 for writing, with its path and its
/// open descriptor. A read stream opens its file when it is created, as Node's does.
unsafe fn open_stream(p: u64, write: bool) -> u64 {
    let flags = if write { libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC } else { libc::O_RDONLY };
    let fd = libc::open(cpath(&utf8(p)).as_ptr(), flags, 0o666 as libc::mode_t);
    if fd < 0 { throw(&io_msg(std::io::Error::last_os_error(), "open", &utf8(p))) }
    crate::stream::stream(if write { 2 } else { 1 }, &utf8(p), fd as i64)
}

crate::effect_fn!(rt_fs_create_read_stream, create_read_stream_code(p) { open_stream(p, false) });

crate::effect_fn!(rt_fs_create_write_stream, create_write_stream_code(p) { open_stream(p, true) });

macro_rules! stat_kind {
    ($($name:ident = $kind:expr;)*) => { $( #[no_mangle] pub unsafe extern "C-unwind" fn $name(s: u64) -> u64 { mode_is(s, $kind) } )* };
}

unsafe fn stat_field(s: u64, i: usize) -> f64 { f64::from_le_bytes(data(s)[8 * i..8 * i + 8].try_into().expect("stats field")) }

unsafe fn mode_is(s: u64, kind: u32) -> u64 { if stat_field(s, 2) as u32 & 0o170000 == kind { TRUE } else { FALSE } }

stat_kind! {
    rt_stats_is_block_device = 0o060000;
    rt_stats_is_character_device = 0o020000;
    rt_stats_is_directory = 0o040000;
    rt_stats_is_fifo = 0o010000;
    rt_stats_is_file = 0o100000;
    rt_stats_is_socket = 0o140000;
    rt_stats_is_symbolic_link = 0o120000;
}

macro_rules! stat_num {
    ($($name:ident = $i:expr;)*) => { $( #[no_mangle] pub unsafe extern "C-unwind" fn $name(s: u64) -> u64 { num(stat_field(s, $i)) } )* };
}

stat_num! {
    rt_stats_dev = 0;
    rt_stats_ino = 1;
    rt_stats_mode = 2;
    rt_stats_nlink = 3;
    rt_stats_uid = 4;
    rt_stats_gid = 5;
    rt_stats_rdev = 6;
    rt_stats_size = 7;
    rt_stats_blksize = 8;
    rt_stats_blocks = 9;
    rt_stats_atime_ms = 10;
    rt_stats_mtime_ms = 11;
    rt_stats_ctime_ms = 12;
    rt_stats_birthtime_ms = 13;
}

macro_rules! fs_constant {
    ($($name:ident = $value:expr;)*) => { $( #[no_mangle] pub unsafe extern "C-unwind" fn $name() -> u64 { imm($value) } )* };
}

fs_constant! {
    rt_fs_f_ok = 0;
    rt_fs_x_ok = 1;
    rt_fs_w_ok = 2;
    rt_fs_r_ok = 4;
    rt_fs_copy_file_excl = 1;
    rt_fs_copy_file_ficlone = 2;
    rt_fs_copy_file_ficlone_force = 4;
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_copy_mode_or(a: u64, b: u64) -> u64 { imm(int_of(a) | int_of(b)) }

/// `Data.JSDate`: a date is the number of milliseconds since the epoch, boxed as a Number.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_from_instant(instant: u64) -> u64 { inc(instant); instant }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_to_instant(just: u64, nothing: u64, date: u64) -> u64 {
    let ms = crate::buffer::num_of(date);
    if ms.is_nan() { inc(nothing); nothing } else { inc(just); rt_apply(just, num(ms)) }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_is_valid(date: u64) -> u64 { if crate::buffer::num_of(date).is_nan() { FALSE } else { TRUE } }

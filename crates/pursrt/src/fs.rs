//! Node's `fs` synchronous functions, and `Stats`. A Stats value is a buffer of fourteen little-endian f64s in Node's
//! field order (dev, ino, mode, nlink, uid, gid, rdev, size, blksize, blocks, atimeMs, mtimeMs, ctimeMs,
//! birthtimeMs), so every accessor is one read. A failed call ends the process as an uncaught exception does.
use super::*;
use crate::buffer::{data, decode, encode, encoding, int_of, new_buf, num};
use crate::node::uncaught;
use crate::string::{new_str, utf8};
use std::ffi::OsString;
use std::path::PathBuf;
use std::fs::{self, Metadata, OpenOptions};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

const ENCODING: i64 = 19;
const RECURSIVE: i64 = 20;
const FORCE: i64 = 21;

unsafe fn field(r: u64, label: i64) -> Option<u64> {
    let p = r as *mut u64;
    (0..fields(p) / 2).map(|i| 1 + 2 * i).find(|&k| *p.add(k) == imm(label)).map(|k| *p.add(k + 1))
}

unsafe fn flag(r: u64, label: i64) -> bool { field(r, label).is_some_and(|v| v == TRUE) }

unsafe fn path(p: u64) -> PathBuf { OsString::from_encoded_bytes_unchecked(utf8(p).into_owned()).into() }

/// Node's message for a failed call: the code and description of the errno, the syscall and the path.
fn io_fail(e: std::io::Error, syscall: &str, path: u64) -> ! {
    let (code, text) = match e.raw_os_error() {
        Some(1) => ("EPERM", "operation not permitted"),
        Some(2) => ("ENOENT", "no such file or directory"),
        Some(13) => ("EACCES", "permission denied"),
        Some(17) => ("EEXIST", "file already exists"),
        Some(20) => ("ENOTDIR", "not a directory"),
        Some(21) => ("EISDIR", "illegal operation on a directory"),
        Some(39) => ("ENOTEMPTY", "directory not empty"),
        _ => ("EIO", "i/o error"),
    };
    let p = String::from_utf8_lossy(&unsafe { utf8(path) }).into_owned();
    uncaught(&format!("{code}: {text}, {syscall} '{p}'"))
}

/// The bytes a write stores: a string in the `encoding` option (UTF-8 by default), or a buffer as it is.
unsafe fn payload(v: u64, opts: u64) -> Vec<u8> {
    if tag(v as *mut u64) == STR {
        let enc = field(opts, ENCODING).map_or(encoding(b"utf8"), |e| encoding(&utf8(e)));
        encode(&utf8(v), enc)
    } else {
        data(v).to_vec()
    }
}

unsafe fn stats(m: &Metadata) -> u64 {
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
    let bytes: Vec<u8> = fields.iter().flat_map(|f| f.to_le_bytes()).collect();
    new_buf(&[&bytes])
}

unsafe fn stat_field(s: u64, i: usize) -> f64 { f64::from_le_bytes(data(s)[8 * i..8 * i + 8].try_into().expect("stats field")) }

unsafe fn mode_is(s: u64, kind: u32) -> u64 { if stat_field(s, 2) as u32 & 0o170000 == kind { TRUE } else { FALSE } }

crate::effect_fn!(rt_fs_read_file, read_file_code(p, opts) {
    match fs::read(path(p)) {
        Ok(b) => match field(opts, ENCODING) {
            Some(e) => new_str(&[&decode(&b, encoding(&utf8(e)))]),
            None => new_buf(&[&b]),
        },
        Err(e) => io_fail(e, "open", p),
    }
});

crate::effect_fn!(rt_fs_write_file, write_file_code(p, v, opts) {
    if let Err(e) = fs::write(path(p), payload(v, opts)) { io_fail(e, "open", p) }
    UNIT
});

crate::effect_fn!(rt_fs_append_file, append_file_code(p, v, opts) {
    use std::io::Write;
    let r = OpenOptions::new().append(true).create(true).open(path(p)).and_then(|mut f| f.write_all(&payload(v, opts)));
    if let Err(e) = r { io_fail(e, "open", p) }
    UNIT
});

crate::effect_fn!(rt_fs_exists, exists_code(p) {
    if fs::metadata(path(p)).is_ok() { TRUE } else { FALSE }
});

crate::effect_fn!(rt_fs_stat, stat_code(p) {
    match fs::metadata(path(p)) {
        Ok(m) => stats(&m),
        Err(e) => io_fail(e, "stat", p),
    }
});

crate::effect_fn!(rt_fs_lstat, lstat_code(p) {
    match fs::symlink_metadata(path(p)) {
        Ok(m) => stats(&m),
        Err(e) => io_fail(e, "lstat", p),
    }
});

crate::effect_fn!(rt_fs_mkdir, mkdir_code(p, opts) {
    let r = if flag(opts, RECURSIVE) { fs::create_dir_all(path(p)) } else { fs::create_dir(path(p)) };
    if let Err(e) = r { io_fail(e, "mkdir", p) }
    UNIT
});

crate::effect_fn!(rt_fs_readdir, readdir_code(p) {
    let dir = fs::read_dir(path(p)).unwrap_or_else(|e| io_fail(e, "scandir", p));
    let mut names: Vec<Vec<u8>> = dir.map(|e| e.unwrap_or_else(|e| io_fail(e, "scandir", p)).file_name().into_encoded_bytes()).collect();
    names.sort();
    let arr = rt_alloc(ARR, 1 + names.len() as u64);
    *arr.add(1) = names.len() as u64;
    for (i, n) in names.iter().enumerate() { *arr.add(2 + i) = new_str(&[n]) }
    arr as u64
});

crate::effect_fn!(rt_fs_unlink, unlink_code(p) {
    if let Err(e) = fs::remove_file(path(p)) { io_fail(e, "unlink", p) }
    UNIT
});

crate::effect_fn!(rt_fs_rename, rename_code(from, to) {
    if let Err(e) = fs::rename(path(from), path(to)) { io_fail(e, "rename", from) }
    UNIT
});

crate::effect_fn!(rt_fs_rmdir, rmdir_code(p) {
    if let Err(e) = fs::remove_dir(path(p)) { io_fail(e, "rmdir", p) }
    UNIT
});

crate::effect_fn!(rt_fs_rm, rm_code(p, opts) {
    let r = match fs::symlink_metadata(path(p)) {
        Ok(m) if m.is_dir() && flag(opts, RECURSIVE) => fs::remove_dir_all(path(p)),
        Ok(m) if m.is_dir() => fs::remove_dir(path(p)),
        Ok(_) => fs::remove_file(path(p)),
        Err(e) => Err(e),
    };
    match r {
        Err(e) if !(flag(opts, FORCE) && e.kind() == std::io::ErrorKind::NotFound) => io_fail(e, "rm", p),
        _ => UNIT,
    }
});

crate::effect_fn!(rt_fs_copy_file, copy_file_code(from, to, mode) {
    if int_of(mode) & 1 != 0 && fs::metadata(path(to)).is_ok() {
        uncaught(&format!("EEXIST: file already exists, copyfile '{}'", String::from_utf8_lossy(&utf8(to))))
    }
    if let Err(e) = fs::copy(path(from), path(to)) { io_fail(e, "copyfile", from) }
    UNIT
});

crate::effect_fn!(rt_fs_truncate, truncate_code(p, len) {
    let r = OpenOptions::new().write(true).open(path(p)).and_then(|f| f.set_len(int_of(len) as u64));
    if let Err(e) = r { io_fail(e, "open", p) }
    UNIT
});

crate::effect_fn!(rt_fs_chmod, chmod_code(p, mode) {
    let bits = u32::from_str_radix(&String::from_utf8_lossy(&utf8(mode)), 8).unwrap_or_else(|_| uncaught("invalid mode"));
    if let Err(e) = fs::set_permissions(path(p), fs::Permissions::from_mode(bits)) { io_fail(e, "chmod", p) }
    UNIT
});

macro_rules! stat_kind {
    ($($name:ident = $kind:expr;)*) => { $( #[no_mangle] pub unsafe extern "C-unwind" fn $name(s: u64) -> u64 { mode_is(s, $kind) } )* };
}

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

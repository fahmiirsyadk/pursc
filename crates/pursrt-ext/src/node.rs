//! Node's `path` and `process` modules, and the failure path the other Node areas share. Paths are pure
//! functions on bytes (path.rs); what depends on the process (the working directory, argv) runs in an effect.
use super::*;
use std::os::unix::ffi::OsStringExt;

/// A runtime import that returns an Effect: `$name` builds the effect over its arguments, and `$code` runs `$body`
/// with them when the effect is applied to unit.
#[macro_export]
macro_rules! effect_fn {
    ($name:ident, $code:ident() $body:block) => {
        #[no_mangle]
        pub unsafe extern "C-unwind" fn $name() -> u64 { $crate::effect($code, &[]) }

        extern "C-unwind" fn $code(_: u64, _: u64) -> u64 { unsafe { $body } }
    };
    ($name:ident, $code:ident($($arg:ident),+) $body:block) => {
        #[no_mangle]
        pub unsafe extern "C-unwind" fn $name($($arg: u64),+) -> u64 { $crate::effect($code, &[$($arg),+]) }

        extern "C-unwind" fn $code(f: u64, _: u64) -> u64 {
            unsafe {
                let mut _i = 0usize;
                $(let $arg = $crate::cap(f, _i); _i += 1;)+
                $body
            }
        }
    };
}

pub(crate) fn cwd() -> Vec<u8> {
    std::env::current_dir().map(|d| d.into_os_string().into_vec()).unwrap_or_else(|e| uncaught(&e.to_string()))
}

/// The strings of a borrowed array.
unsafe fn strs(arr: u64) -> Vec<Vec<u8>> { elems(arr).iter().map(|&s| utf8(s).to_vec()).collect() }

fn refs(v: &[Vec<u8>]) -> Vec<&[u8]> { v.iter().map(Vec::as_slice).collect() }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_normalize(p: u64) -> u64 { new_str(&[&path::normalize(&utf8(p))]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_concat(segments: u64) -> u64 { new_str(&[&path::join(&refs(&strs(segments)))]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_resolve(from: u64, to: u64) -> u64 { effect(resolve_code, &[from, to]) }

extern "C-unwind" fn resolve_code(f: u64, _: u64) -> u64 {
    unsafe {
        let mut segments = strs(cap(f, 0));
        segments.push(utf8(cap(f, 1)).to_vec());
        new_str(&[&path::resolve(&refs(&segments), &cwd())])
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_relative(from: u64, to: u64) -> u64 { new_str(&[&path::relative(&utf8(from), &utf8(to), &cwd())]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_dirname(p: u64) -> u64 { new_str(&[&path::normalize(&path::dirname(&utf8(p)))]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_basename(p: u64) -> u64 { new_str(&[&path::basename(&utf8(p), None)]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_basename_ext(p: u64, ext: u64) -> u64 { new_str(&[&path::basename(&utf8(p), Some(&utf8(ext)))]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_extname(p: u64) -> u64 { new_str(&[&path::extname(&utf8(p))]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_is_absolute(p: u64) -> u64 { if path::is_absolute(&utf8(p)) { TRUE } else { FALSE } }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_sep() -> u64 { new_str(&[b"/"]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_delimiter() -> u64 { new_str(&[b":"]) }

/// A record of the five strings of `parse`, under the labels root, dir, base, ext and name.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_path_parse(p: u64) -> u64 {
    let parts = path::parse(&utf8(p));
    let r = rt_alloc(REC, 10);
    for (i, part) in parts.iter().enumerate() {
        *r.add(1 + 2 * i) = [label::ROOT, label::DIR, label::BASE, label::EXT, label::NAME][i];
        *r.add(2 + 2 * i) = new_str(&[part.as_slice()]);
    }
    r as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_argv() -> u64 { effect(argv_code, &[]) }

extern "C-unwind" fn argv_code(_: u64, _: u64) -> u64 {
    unsafe {
        let args: Vec<Vec<u8>> = std::env::args_os().map(|a| a.into_vec()).collect();
        let exe = std::env::current_exe().map(|e| e.into_os_string().into_vec()).unwrap_or_else(|_| args[0].clone());
        let all: Vec<&[u8]> = std::iter::once(exe.as_slice()).chain(args.iter().map(|a| a.as_slice())).collect();
        let arr = rt_alloc(ARR, 1 + all.len() as u64);
        *arr.add(1) = all.len() as u64;
        for (i, a) in all.iter().enumerate() { *arr.add(2 + i) = new_str(&[*a]) }
        arr as u64
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_cwd() -> u64 { effect(cwd_code, &[]) }

extern "C-unwind" fn cwd_code(_: u64, _: u64) -> u64 { unsafe { new_str(&[&cwd()]) } }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_chdir(dir: u64) -> u64 { effect(chdir_code, &[dir]) }

extern "C-unwind" fn chdir_code(f: u64, _: u64) -> u64 {
    unsafe {
        if let Err(e) = std::env::set_current_dir(std::ffi::OsStr::from_encoded_bytes_unchecked(&utf8(cap(f, 0)))) { throw(&e.to_string()) }
        UNIT
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_exit(code: u64) -> u64 { effect(exit_code, &[code]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_exit_ok() -> u64 { effect(exit_default_code, &[]) }

/// `process.exit()` with no code exits with `process.exitCode`, or 0 when it is unset.
extern "C-unwind" fn exit_default_code(_: u64, _: u64) -> u64 { unsafe { std::process::exit(rt_exit_code().max(0) as i32) } }

extern "C-unwind" fn exit_code(f: u64, _: u64) -> u64 { unsafe { std::process::exit((cap(f, 0) as i64 >> 1) as i32) } }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_pid() -> u64 { imm(std::process::id() as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_ppid() -> u64 { imm(libc::getppid() as i64) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_platform() -> u64 {
    let name: &[u8] = if cfg!(target_os = "macos") {
        b"darwin"
    } else if cfg!(target_os = "windows") {
        b"win32"
    } else if cfg!(target_os = "freebsd") {
        b"freebsd"
    } else {
        b"linux"
    };
    new_str(&[name])
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_get_env() -> u64 { effect(get_env_code, &[]) }

extern "C-unwind" fn get_env_code(_: u64, _: u64) -> u64 {
    unsafe {
        let mut pairs = Vec::new();
        for (k, v) in std::env::vars_os() {
            pairs.push(new_str(&[&k.into_encoded_bytes()]));
            pairs.push(new_str(&[&v.into_encoded_bytes()]));
        }
        rt_obj_new(pairs.as_ptr(), (pairs.len() / 2) as u64)
    }
}

crate::effect_fn!(rt_process_set_env, set_env_code(key, val) {
    let k = std::ffi::OsString::from_encoded_bytes_unchecked(utf8(key).to_vec());
    let v = std::ffi::OsString::from_encoded_bytes_unchecked(utf8(val).to_vec());
    std::env::set_var(k, v);
    UNIT
});

crate::effect_fn!(rt_process_unset_env, unset_env_code(key) {
    let k = std::ffi::OsString::from_encoded_bytes_unchecked(utf8(key).to_vec());
    std::env::remove_var(k);
    UNIT
});

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_exec_path() -> u64 { effect(exec_path_code, &[]) }

extern "C-unwind" fn exec_path_code(_: u64, _: u64) -> u64 {
    unsafe {
        let exe = std::env::current_exe().map(|e| e.into_os_string().into_vec()).unwrap_or_default();
        new_str(&[&exe])
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_argv0() -> u64 { effect(argv0_code, &[]) }

extern "C-unwind" fn argv0_code(_: u64, _: u64) -> u64 {
    unsafe {
        let arg0 = std::env::args_os().next().map(|a| a.into_vec()).unwrap_or_default();
        new_str(&[&arg0])
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_os_eol() -> u64 { new_str(&[b"\n"]) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_os_dev_null() -> u64 { new_str(&[b"/dev/null"]) }

crate::effect_fn!(rt_os_arch, os_arch_code() {
    let arch: &[u8] = if cfg!(target_arch = "aarch64") {
        b"arm64"
    } else if cfg!(target_arch = "x86_64") {
        b"x64"
    } else {
        std::env::consts::ARCH.as_bytes()
    };
    new_str(&[arch])
});

crate::effect_fn!(rt_os_endianness, os_endianness_code() {
    new_str(&[if cfg!(target_endian = "little") { b"LE" } else { b"BE" }])
});

crate::effect_fn!(rt_os_homedir, os_homedir_code() {
    let h = std::env::var_os("HOME").map(|v| v.into_vec()).unwrap_or_default();
    new_str(&[&h])
});

crate::effect_fn!(rt_os_tmpdir, os_tmpdir_code() {
    for key in ["TMPDIR", "TMP", "TEMP"] {
        if let Some(v) = std::env::var_os(key) {
            let mut b = v.into_vec();
            while b.len() > 1 && b.ends_with(b"/") { b.pop(); }
            if !b.is_empty() { return new_str(&[&b]) }
        }
    }
    new_str(&[b"/tmp"])
});

unsafe fn uname_str(pick: fn(&libc::utsname) -> &[libc::c_char]) -> u64 {
    let mut u: libc::utsname = std::mem::zeroed();
    if libc::uname(&mut u) != 0 { return new_str(&[b""]) }
    let s = pick(&u);
    let len = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    let bytes = std::slice::from_raw_parts(s.as_ptr() as *const u8, len);
    new_str(&[bytes])
}

crate::effect_fn!(rt_os_hostname, os_hostname_code() { uname_str(|u| &u.nodename) });
crate::effect_fn!(rt_os_machine, os_machine_code() { uname_str(|u| &u.machine) });
crate::effect_fn!(rt_os_release, os_release_code() { uname_str(|u| &u.release) });
crate::effect_fn!(rt_os_type, os_type_code() { uname_str(|u| &u.sysname) });
crate::effect_fn!(rt_os_version, os_version_code() { uname_str(|u| &u.version) });

fn uptime_secs() -> f64 {
    #[cfg(target_os = "linux")]
    if let Ok(s) = std::fs::read_to_string("/proc/uptime") {
        if let Some(secs) = s.split_whitespace().next().and_then(|t| t.parse::<f64>().ok()) {
            return secs;
        }
    }
    unsafe {
        let mut ts: libc::timespec = std::mem::zeroed();
        if libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) == 0 {
            return ts.tv_sec as f64 + (ts.tv_nsec as f64) * 1e-9;
        }
    }
    0.0
}

fn load_avgs() -> [f64; 3] {
    #[cfg(target_os = "linux")]
    if let Ok(s) = std::fs::read_to_string("/proc/loadavg") {
        let mut xs = [0.0; 3];
        for (i, tok) in s.split_whitespace().take(3).enumerate() {
            if let Ok(v) = tok.parse::<f64>() { xs[i] = v; }
        }
        return xs;
    }
    #[cfg(not(target_os = "linux"))]
    unsafe {
        let mut xs = [0.0f64; 3];
        if libc::getloadavg(xs.as_mut_ptr(), 3) > 0 { return xs }
    }
    [0.0; 3]
}

crate::effect_fn!(rt_os_uptime, os_uptime_code() { boxed_num(uptime_secs()) });

crate::effect_fn!(rt_os_loadavg, os_loadavg_code() {
    let xs = load_avgs();
    let arr = rt_alloc(ARR, 4);
    *arr.add(1) = 3;
    for (i, x) in xs.into_iter().enumerate() { *arr.add(2 + i) = boxed_num(x); }
    arr as u64
});

crate::effect_fn!(rt_process_set_exit_code, set_exit_code_code(code) {
    rt_set_exit_code(crate::buffer::int_of(code));
    UNIT
});

// `process.exitCode` as a `Nullable Int`: null until it is set.
crate::effect_fn!(rt_process_get_exit_code, get_exit_code_code() {
    match rt_exit_code() { -1 => NULLISH, c => imm(c) }
});

crate::effect_fn!(rt_process_uptime, uptime_code() { boxed_num(rt_uptime()) });

// The resident set size in bytes: the current size from `/proc/self/statm` on Linux, the peak elsewhere.
crate::effect_fn!(rt_process_memory_rss, memory_rss_code() {
    let page = libc::sysconf(libc::_SC_PAGESIZE).max(1) as i64;
    let current = std::fs::read_to_string("/proc/self/statm").ok()
        .and_then(|s| s.split_whitespace().nth(1).and_then(|n| n.parse::<i64>().ok()))
        .map(|pages| pages * page);
    let rss = current.unwrap_or_else(|| {
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut u);
        if cfg!(target_os = "macos") { u.ru_maxrss as i64 } else { u.ru_maxrss as i64 * 1024 }
    });
    imm(rss.min(i32::MAX as i64))
});

// A native program takes no runtime options, so `process.execArgv` is empty.
crate::effect_fn!(rt_process_exec_argv, exec_argv_code() {
    let arr = rt_alloc(ARR, 1);
    *arr.add(1) = 0;
    arr as u64
});

// Runs the effect on the event loop once the current code has returned, before timers and I/O that are already due.
crate::effect_fn!(rt_process_next_tick, next_tick_code(cb) {
    let cb = Own::share(cb);
    spawn(async move { dec(rt_apply(cb.into_raw(), UNIT)) });
    UNIT
});

/// `process.stdin`, `process.stdout` and `process.stderr`: one stream each for the whole program, so a listener added
/// through one reference is seen through every other. Standard input is read like a file stream once something listens
/// for its data; the two outputs are written as a file write stream is, straight to the descriptor.
static mut STDIO: [u64; 3] = [0; 3];

unsafe fn stdio(fd: usize) -> u64 {
    if STDIO[fd] == 0 {
        let kind = if fd == 0 { crate::stream::READ_FILE } else { crate::stream::WRITE_FILE };
        let s = crate::stream::stream(kind, b"", fd as i64);
        rt_immortal(s);
        STDIO[fd] = s;
    }
    STDIO[fd]
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_stdin() -> u64 { stdio(0) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_stdout() -> u64 { stdio(1) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_stderr() -> u64 { stdio(2) }

/// Whether a standard stream is a terminal. Node's own `process.stdinIsTTY` is undefined (the package reads a property
/// Node doesn't have), which shows as false; pursc answers what the name says.
unsafe fn is_tty(fd: i32) -> u64 { if libc::isatty(fd) == 1 { TRUE } else { FALSE } }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_stdin_is_tty() -> u64 { is_tty(0) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_stdout_is_tty() -> u64 { is_tty(1) }

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_process_stderr_is_tty() -> u64 { is_tty(2) }

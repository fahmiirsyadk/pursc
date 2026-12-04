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
pub unsafe extern "C-unwind" fn rt_process_exit_ok() -> u64 { effect(exit_code, &[imm(0)]) }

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

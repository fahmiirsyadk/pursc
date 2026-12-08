//! Synchronous `Node.ChildProcess` primitives (`execSync`, `execFileSync`, `spawnSync`) and `Types` helpers.
use super::*;
use crate::buffer::{data, int_of, new_buf};
use crate::fs::field;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};

fn signal_name(sig: i32) -> &'static str {
    match sig {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGILL => "SIGILL",
        libc::SIGABRT => "SIGABRT",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGALRM => "SIGALRM",
        libc::SIGTERM => "SIGTERM",
        _ => "UNKNOWN",
    }
}

unsafe fn payload_bytes(v: u64) -> Vec<u8> {
    if v & 1 == 1 || matches!(tag(v as *mut u64), STR | WSTR) {
        utf8(v).to_vec()
    } else {
        data(v).to_vec()
    }
}

unsafe fn opt(opts: u64, lbl: u64) -> Option<u64> {
    (opts != 0).then(|| field(opts, lbl)).flatten().filter(|&v| v != NULLISH)
}

struct CmdOut {
    pid: u32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    status: Option<i32>,
    signal: Option<i32>,
    error: Option<String>,
}

unsafe fn run_command(prog: &str, args: &[String], opts: u64, force_shell: bool) -> (CmdOut, bool) {
    let shell_val = opt(opts, label::SHELL);
    let shell = if force_shell || shell_val == Some(TRUE) {
        Some("/bin/sh".to_string())
    } else {
        shell_val.filter(|&v| v != FALSE).map(|s| text(s))
    };
    let mut cmd = if let Some(sh) = shell {
        let mut c = Command::new(sh);
        c.arg("-c").arg(prog);
        c
    } else {
        let mut c = Command::new(prog);
        c.args(args);
        c
    };

    if let Some(c) = opt(opts, label::CWD) {
        cmd.current_dir(text(c));
    }
    let input = opt(opts, label::INPUT).map(|v| payload_bytes(v));
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let as_str = opt(opts, label::ENCODING).is_some_and(|e| !text(e).eq_ignore_ascii_case("buffer"));
    let err_out = |e: std::io::Error| {
        (CmdOut { pid: 0, stdout: vec![], stderr: vec![], status: None, signal: None, error: Some(e.to_string()) }, as_str)
    };

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return err_out(e),
    };
    let pid = child.id();
    if let Some(bytes) = input {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&bytes);
        }
    }
    match child.wait_with_output() {
        Ok(o) => (
            CmdOut {
                pid,
                stdout: o.stdout,
                stderr: o.stderr,
                status: o.status.code(),
                signal: o.status.signal(),
                error: None,
            },
            as_str,
        ),
        Err(e) => err_out(e),
    }
}

unsafe fn encode_out(bytes: &[u8], as_str: bool) -> u64 {
    if as_str { new_str(&[bytes]) } else { new_buf(&[bytes]) }
}

unsafe fn sync_throw(prog: &str, args: &[String], opts: u64, force_shell: bool) -> u64 {
    let (res, as_str) = run_command(prog, args, opts, force_shell);
    if let Some(err) = res.error {
        throw(&format!("ChildProcess: {err}"));
    }
    if res.status != Some(0) {
        let msg = String::from_utf8_lossy(&res.stderr);
        throw(&format!("Command failed ({prog}): {msg}"));
    }
    encode_out(&res.stdout, as_str)
}

unsafe fn spawn_sync_record(prog: &str, args: &[String], opts: u64) -> u64 {
    let (res, as_str) = run_command(prog, args, opts, false);
    let out_v = encode_out(&res.stdout, as_str);
    let err_v = encode_out(&res.stderr, as_str);
    inc(out_v);
    inc(err_v);
    let out_arr = rt_alloc(ARR, 4);
    *out_arr.add(1) = 3;
    *out_arr.add(2) = NULLISH;
    *out_arr.add(3) = out_v;
    *out_arr.add(4) = err_v;

    let status_v = res.status.map_or(NULLISH, |c| imm(c as i64));
    let sig_v = res.signal.map_or(NULLISH, |s| new_str(&[signal_name(s).as_bytes()]));
    let error_v = res.error.as_deref().map_or(NULLISH, |m| new_str(&[m.as_bytes()]));

    // Field labels must be sorted in ascending label ID order:
    // STATUS(26), PID(30), OUTPUT(31), STDOUT(32), STDERR(33), SIGNAL(34), ERROR(35).
    let rec = rt_alloc(REC, 14);
    let fields_sorted = [
        (label::STATUS, status_v),
        (label::PID, imm(res.pid as i64)),
        (label::OUTPUT, out_arr as u64),
        (label::STDOUT, out_v),
        (label::STDERR, err_v),
        (label::SIGNAL, sig_v),
        (label::ERROR, error_v),
    ];
    for (i, (k, v)) in fields_sorted.into_iter().enumerate() {
        *rec.add(1 + 2 * i) = k;
        *rec.add(2 + 2 * i) = v;
    }
    rec as u64
}

unsafe fn str_vec(arr: u64) -> Vec<String> { elems(arr).iter().map(|&s| text(s)).collect() }

crate::effect_fn!(rt_cp_exec_sync, cp_exec_sync_code(cmd) { sync_throw(&text(cmd), &[], 0, true) });

crate::effect_fn!(rt_cp_exec_sync_opts, cp_exec_sync_opts_code(cmd, opts) { sync_throw(&text(cmd), &[], opts, true) });

crate::effect_fn!(rt_cp_exec_file_sync, cp_exec_file_sync_code(cmd, args) {
    sync_throw(&text(cmd), &str_vec(args), 0, false)
});

crate::effect_fn!(rt_cp_exec_file_sync_opts, cp_exec_file_sync_opts_code(cmd, args, opts) {
    sync_throw(&text(cmd), &str_vec(args), opts, false)
});

crate::effect_fn!(rt_cp_spawn_sync, cp_spawn_sync_code(cmd, args) { spawn_sync_record(&text(cmd), &str_vec(args), 0) });

crate::effect_fn!(rt_cp_spawn_sync_opts, cp_spawn_sync_opts_code(cmd, args, opts) {
    spawn_sync_record(&text(cmd), &str_vec(args), opts)
});

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cp_show_kill_signal(v: u64) -> u64 {
    if v & 1 == 1 {
        let s = int_of(v).to_string();
        new_str(&[s.as_bytes()])
    } else {
        inc(v);
        v
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cp_show_shell(v: u64) -> u64 {
    if v == TRUE {
        new_str(&[b"true"])
    } else if v == FALSE {
        new_str(&[b"false"])
    } else {
        inc(v);
        v
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cp_from_kill_signal(from_int: u64, from_str: u64, sig: u64) -> u64 {
    if sig & 1 == 1 {
        inc(from_int);
        rt_apply(from_int, sig)
    } else {
        inc(from_str);
        inc(sig);
        rt_apply(from_str, sig)
    }
}

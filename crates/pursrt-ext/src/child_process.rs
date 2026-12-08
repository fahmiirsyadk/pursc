//! Sync & async `Node.ChildProcess` primitives (`execSync`, `execFileSync`, `spawnSync`, `spawn`, `exec`, `execFile`, `Safe`, and `Types`).
use super::*;
use crate::buffer::{data, int_of, new_buf};
use crate::fs::field;
use crate::stream::{close_pipe_writer, emit, emit_args, register_pipe_writer, stream, stream_id};
use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command as StdCommand, Stdio};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command as TokioCommand;
use tokio::sync::{mpsc::unbounded_channel, oneshot};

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

fn signal_num(name: &str) -> i32 {
    match name {
        "SIGHUP" => libc::SIGHUP,
        "SIGINT" => libc::SIGINT,
        "SIGQUIT" => libc::SIGQUIT,
        "SIGILL" => libc::SIGILL,
        "SIGABRT" => libc::SIGABRT,
        "SIGFPE" => libc::SIGFPE,
        "SIGKILL" => libc::SIGKILL,
        "SIGSEGV" => libc::SIGSEGV,
        "SIGPIPE" => libc::SIGPIPE,
        "SIGALRM" => libc::SIGALRM,
        _ => libc::SIGTERM,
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

unsafe fn str_vec(arr: u64) -> Vec<String> { elems(arr).iter().map(|&s| text(s)).collect() }

struct SpawnSpec {
    shell: Option<String>,
    cwd: Option<String>,
    input: Option<Vec<u8>>,
    as_str: bool,
}

impl SpawnSpec {
    unsafe fn from_opts(opts: u64, force_shell: bool) -> Self {
        let shell_val = opt(opts, label::SHELL);
        let shell = if force_shell || shell_val == Some(TRUE) {
            Some("/bin/sh".to_string())
        } else {
            shell_val.filter(|&v| v != FALSE).map(|s| text(s))
        };
        let cwd = opt(opts, label::CWD).map(|c| text(c));
        let input = opt(opts, label::INPUT).map(|v| payload_bytes(v));
        let as_str = opt(opts, label::ENCODING).is_some_and(|e| !text(e).eq_ignore_ascii_case("buffer"));
        SpawnSpec { shell, cwd, input, as_str }
    }

    fn build_std(&self, prog: &str, args: &[String], pipe_stdin: bool) -> StdCommand {
        let mut c = match &self.shell {
            Some(sh) => {
                let mut cmd = StdCommand::new(sh);
                cmd.arg("-c").arg(prog);
                cmd
            }
            None => {
                let mut cmd = StdCommand::new(prog);
                cmd.args(args);
                cmd
            }
        };
        if let Some(d) = &self.cwd {
            c.current_dir(d);
        }
        c.stdin(if pipe_stdin || self.input.is_some() { Stdio::piped() } else { Stdio::null() });
        c.stdout(Stdio::piped());
        c.stderr(Stdio::piped());
        c
    }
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
    let spec = SpawnSpec::from_opts(opts, force_shell);
    let err_out = |e: std::io::Error| {
        (CmdOut { pid: 0, stdout: vec![], stderr: vec![], status: None, signal: None, error: Some(e.to_string()) }, spec.as_str)
    };
    let mut child = match spec.build_std(prog, args, false).spawn() {
        Ok(c) => c,
        Err(e) => return err_out(e),
    };
    let pid = child.id();
    if let Some(bytes) = &spec.input {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(bytes);
        }
    }
    match child.wait_with_output() {
        Ok(o) => (
            CmdOut { pid, stdout: o.stdout, stderr: o.stderr, status: o.status.code(), signal: o.status.signal(), error: None },
            spec.as_str,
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

struct AsyncChild {
    pid: Option<u32>,
    exit_code: Option<i32>,
    signal_code: Option<&'static str>,
    killed: bool,
    pipe_id: i64,
    stdin_stream: Option<Own>,
    stdout_stream: Option<Own>,
    stderr_stream: Option<Own>,
    file: String,
    args: Vec<String>,
    kill_tx: Option<oneshot::Sender<i32>>,
}

static mut PROCS: BTreeMap<i64, AsyncChild> = BTreeMap::new();
static mut NEXT_PROC_ID: i64 = 0;

async fn pump_reader<R: AsyncRead + Unpin>(mut reader: R, s: Own, as_str: bool, capture: bool) -> Vec<u8> {
    let mut buf = [0u8; 8192];
    let mut all = Vec::new();
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if capture {
                    all.extend_from_slice(&buf[..n]);
                }
                unsafe {
                    let chunk = Own(encode_out(&buf[..n], as_str));
                    emit_args(s.raw(), b"data", &[chunk.raw()]);
                }
            }
        }
    }
    unsafe {
        emit(s.raw(), b"end");
        emit(s.raw(), b"close");
    }
    all
}

unsafe fn err_cell(msg: &str) -> u64 {
    let p = rt_alloc(ERR, 1);
    *p.add(1) = new_str(&[msg.as_bytes()]);
    p as u64
}

unsafe fn release_proc_streams(id: i64) {
    if let Some(p) = PROCS.get_mut(&id) {
        p.stdin_stream = None;
        p.stdout_stream = None;
        p.stderr_stream = None;
        p.kill_tx = None;
    }
}

unsafe fn invoke_exec_cb(f: Own, err_arg: Own, stdout: &[u8], stderr: &[u8], as_str: bool) {
    let out_v = Own(encode_out(stdout, as_str));
    let err_v = Own(encode_out(stderr, as_str));
    let v = rt_apply(rt_apply(rt_apply(f.into_raw(), err_arg.into_raw()), out_v.into_raw()), err_v.into_raw());
    dec(rt_apply(v, UNIT));
}

unsafe fn spawn_async(prog: &str, args: &[String], opts: u64, force_shell: bool, cb: Option<Own>) -> u64 {
    NEXT_PROC_ID += 1;
    let id = NEXT_PROC_ID;
    let spec = SpawnSpec::from_opts(opts, force_shell);
    let (tx, mut rx) = unbounded_channel::<Option<Vec<u8>>>();
    let pipe_id = register_pipe_writer(tx);
    let cp_emit = Own(stream(3, b"", id));
    let stdin_s = Own(stream(4, b"", pipe_id));
    let stdout_s = Own(stream(4, b"", -1));
    let stderr_s = Own(stream(4, b"", -1));

    let std_cmd = spec.build_std(prog, args, true);
    let (kill_tx, kill_rx) = oneshot::channel::<i32>();

    PROCS.insert(
        id,
        AsyncChild {
            pid: None,
            exit_code: None,
            signal_code: None,
            killed: false,
            pipe_id,
            stdin_stream: Some(Own::share(stdin_s.raw())),
            stdout_stream: Some(Own::share(stdout_s.raw())),
            stderr_stream: Some(Own::share(stderr_s.raw())),
            file: prog.to_string(),
            args: args.to_vec(),
            kill_tx: Some(kill_tx),
        },
    );

    let capture = cb.is_some();
    let prog_s = prog.to_string();
    let cp_task = Own::share(cp_emit.raw());
    let as_str = spec.as_str;
    spawn(async move {
        // Yield once so the caller attaches `spawn`/`exit`/`close`/`data` listeners first.
        tokio::task::yield_now().await;
        match TokioCommand::from(std_cmd).spawn() {
            Err(e) => {
                let msg = e.to_string();
                let ev = Own(err_cell(&msg));
                emit_args(cp_task.raw(), b"error", &[ev.raw()]);
                if let Some(f) = cb {
                    invoke_exec_cb(f, ev, &[], &[], as_str);
                }
                close_pipe_writer(pipe_id);
                release_proc_streams(id);
            }
            Ok(mut child) => {
                if let Some(p) = PROCS.get_mut(&id) {
                    p.pid = child.id();
                }
                emit(cp_task.raw(), b"spawn");
                let mut child_in = child.stdin.take();
                let child_out = child.stdout.take();
                let child_err = child.stderr.take();
                let in_task = tokio::task::spawn_local(async move {
                    if let Some(mut stdin) = child_in.take() {
                        while let Some(Some(bytes)) = rx.recv().await {
                            if stdin.write_all(&bytes).await.is_err() { break }
                        }
                    }
                });
                let out_s = Own::share(stdout_s.raw());
                let err_s = Own::share(stderr_s.raw());
                let out_task = tokio::task::spawn_local(async move {
                    match child_out {
                        Some(r) => pump_reader(r, out_s, as_str, capture).await,
                        None => Vec::new(),
                    }
                });
                let err_task = tokio::task::spawn_local(async move {
                    match child_err {
                        Some(r) => pump_reader(r, err_s, as_str, capture).await,
                        None => Vec::new(),
                    }
                });

                let status = tokio::select! {
                    st = child.wait() => st,
                    sig = kill_rx => {
                        if let Ok(sig) = sig {
                            if let Some(raw_pid) = child.id() {
                                libc::kill(raw_pid as i32, sig);
                            }
                        }
                        child.wait().await
                    }
                };
                in_task.abort();
                close_pipe_writer(pipe_id);
                let out_bytes = out_task.await.unwrap_or_default();
                let err_bytes = err_task.await.unwrap_or_default();

                let (code, sig) = match status {
                    Ok(st) => (st.code(), st.signal().map(signal_name)),
                    Err(_) => (None, None),
                };
                if let Some(p) = PROCS.get_mut(&id) {
                    p.exit_code = code;
                    p.signal_code = sig;
                    p.kill_tx = None;
                }
                let code_v = code.map_or(NULLISH, |c| imm(c as i64));
                let sig_v = sig.map_or(Own(NULLISH), |s| Own(new_str(&[s.as_bytes()])));
                emit_args(cp_task.raw(), b"exit", &[code_v, sig_v.raw()]);
                emit_args(cp_task.raw(), b"close", &[code_v, sig_v.raw()]);

                if let Some(f) = cb {
                    let err_arg = if code == Some(0) {
                        Own(NULLISH)
                    } else {
                        let msg = String::from_utf8_lossy(&err_bytes);
                        Own(err_cell(&format!("Command failed ({prog_s}): {msg}")))
                    };
                    invoke_exec_cb(f, err_arg, &out_bytes, &err_bytes, as_str);
                }
                release_proc_streams(id);
            }
        }
    });

    cp_emit.into_raw()
}

crate::effect_fn!(rt_cp_exec_sync, cp_exec_sync_code(cmd) { sync_throw(&text(cmd), &[], 0, true) });
crate::effect_fn!(rt_cp_exec_sync_opts, cp_exec_sync_opts_code(cmd, opts) { sync_throw(&text(cmd), &[], opts, true) });
crate::effect_fn!(rt_cp_exec_file_sync, cp_exec_file_sync_code(cmd, args) { sync_throw(&text(cmd), &str_vec(args), 0, false) });
crate::effect_fn!(rt_cp_exec_file_sync_opts, cp_exec_file_sync_opts_code(cmd, args, opts) { sync_throw(&text(cmd), &str_vec(args), opts, false) });
crate::effect_fn!(rt_cp_spawn_sync, cp_spawn_sync_code(cmd, args) { spawn_sync_record(&text(cmd), &str_vec(args), 0) });
crate::effect_fn!(rt_cp_spawn_sync_opts, cp_spawn_sync_opts_code(cmd, args, opts) { spawn_sync_record(&text(cmd), &str_vec(args), opts) });

crate::effect_fn!(rt_cp_spawn, cp_spawn_code(cmd, args) { spawn_async(&text(cmd), &str_vec(args), 0, false, None) });
crate::effect_fn!(rt_cp_spawn_opts, cp_spawn_opts_code(cmd, args, opts) { spawn_async(&text(cmd), &str_vec(args), opts, false, None) });
crate::effect_fn!(rt_cp_exec, cp_exec_code(cmd) { spawn_async(&text(cmd), &[], 0, true, None) });
crate::effect_fn!(rt_cp_exec_opts, cp_exec_opts_code(cmd, opts) { spawn_async(&text(cmd), &[], opts, true, None) });
crate::effect_fn!(rt_cp_exec_cb, cp_exec_cb_code(cmd, cb) { spawn_async(&text(cmd), &[], 0, true, Some(Own::share(cb))) });
crate::effect_fn!(rt_cp_exec_opts_cb, cp_exec_opts_cb_code(cmd, opts, cb) { spawn_async(&text(cmd), &[], opts, true, Some(Own::share(cb))) });
crate::effect_fn!(rt_cp_exec_file, cp_cp_exec_file_code(cmd, args) { spawn_async(&text(cmd), &str_vec(args), 0, false, None) });
crate::effect_fn!(rt_cp_exec_file_opts, cp_exec_file_opts_code(cmd, args, opts) { spawn_async(&text(cmd), &str_vec(args), opts, false, None) });
crate::effect_fn!(rt_cp_exec_file_cb, cp_exec_file_cb_code(cmd, args, cb) { spawn_async(&text(cmd), &str_vec(args), 0, false, Some(Own::share(cb))) });
crate::effect_fn!(rt_cp_exec_file_opts_cb, cp_exec_file_opts_cb_code(cmd, args, opts, cb) { spawn_async(&text(cmd), &str_vec(args), opts, false, Some(Own::share(cb))) });

unsafe fn proc_stream(cp: u64, pick: fn(&AsyncChild) -> Option<&Own>) -> u64 {
    PROCS
        .get(&stream_id(cp))
        .and_then(pick)
        .map_or(NULLISH, |s| { inc(s.raw()); s.raw() })
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cp_stdin(cp: u64) -> u64 { proc_stream(cp, |p| p.stdin_stream.as_ref()) }
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cp_stdout(cp: u64) -> u64 { proc_stream(cp, |p| p.stdout_stream.as_ref()) }
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cp_stderr(cp: u64) -> u64 { proc_stream(cp, |p| p.stderr_stream.as_ref()) }

crate::effect_fn!(rt_cp_pid, cp_pid_code(cp) {
    PROCS.get(&stream_id(cp)).and_then(|p| p.pid).map_or(NULLISH, |id| imm(id as i64))
});
crate::effect_fn!(rt_cp_exit_code, cp_exit_code_code(cp) {
    PROCS.get(&stream_id(cp)).and_then(|p| p.exit_code).map_or(NULLISH, |c| imm(c as i64))
});
crate::effect_fn!(rt_cp_signal_code, cp_signal_code_code(cp) {
    PROCS.get(&stream_id(cp)).and_then(|p| p.signal_code).map_or(NULLISH, |s| new_str(&[s.as_bytes()]))
});

unsafe fn send_kill(cp: u64, sig: i32) -> u64 {
    let Some(p) = PROCS.get_mut(&stream_id(cp)) else { return FALSE };
    if p.exit_code.is_some() || p.signal_code.is_some() { return FALSE }
    p.killed = true;
    close_pipe_writer(p.pipe_id);
    if sig == 0 {
        return p.pid.is_some_and(|raw| libc::kill(raw as i32, 0) == 0).then_some(TRUE).unwrap_or(FALSE);
    }
    if let Some(tx) = p.kill_tx.take() {
        let _ = tx.send(sig);
        TRUE
    } else if let Some(raw) = p.pid {
        if libc::kill(raw as i32, sig) == 0 { TRUE } else { FALSE }
    } else {
        FALSE
    }
}

crate::effect_fn!(rt_cp_kill, cp_kill_code(cp) { send_kill(cp, libc::SIGTERM) });
crate::effect_fn!(rt_cp_kill_sig, cp_kill_sig_code(cp, sig) {
    let s = if sig & 1 == 1 { int_of(sig) as i32 } else { signal_num(&text(sig)) };
    send_kill(cp, s)
});
crate::effect_fn!(rt_cp_killed, cp_killed_code(cp) {
    if PROCS.get(&stream_id(cp)).is_some_and(|p| p.killed) { TRUE } else { FALSE }
});
crate::effect_fn!(rt_cp_connected, cp_connected_code(_cp) { FALSE });
crate::effect_fn!(rt_cp_disconnect, cp_disconnect_code(_cp) { UNIT });
crate::effect_fn!(rt_cp_ref, cp_ref_code(_cp) { UNIT });
crate::effect_fn!(rt_cp_unref, cp_unref_code(_cp) { UNIT });

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cp_spawn_file(cp: u64) -> u64 {
    PROCS.get(&stream_id(cp)).map_or_else(|| new_str(&[b""]), |p| new_str(&[p.file.as_bytes()]))
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cp_spawn_args(cp: u64) -> u64 {
    let xs: Vec<u64> = PROCS
        .get(&stream_id(cp))
        .map(|p| p.args.iter().map(|s| new_str(&[s.as_bytes()])).collect())
        .unwrap_or_default();
    let arr = rt_alloc(ARR, 1 + xs.len() as u64);
    *arr.add(1) = xs.len() as u64;
    for (i, x) in xs.into_iter().enumerate() {
        *arr.add(2 + i) = x;
    }
    arr as u64
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cp_show_kill_signal(v: u64) -> u64 {
    if v & 1 == 1 { new_str(&[int_of(v).to_string().as_bytes()]) } else { inc(v); v }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_cp_show_shell(v: u64) -> u64 {
    if v == TRUE { new_str(&[b"true"]) } else if v == FALSE { new_str(&[b"false"]) } else { inc(v); v }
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

//! Node's `path` and `process` modules, implemented in pursrt's node.rs. `LABELS` are the record labels the runtime
//! builds, registered after the Aff, array and string labels so that their numbers are fixed.
use super::Ext;

pub const LABELS: [&str; 8] = ["root", "dir", "base", "ext", "name", "encoding", "recursive", "force"];

pub const EXT: &[Ext] = &[
    ("Node.Path.normalize", "rt_path_normalize", 1, false),
    ("Node.Path.concat", "rt_path_concat", 1, false),
    ("Node.Path.resolve", "rt_path_resolve", 2, false),
    ("Node.Path.relative", "rt_path_relative", 2, false),
    ("Node.Path.dirname", "rt_path_dirname", 1, false),
    ("Node.Path.basename", "rt_path_basename", 1, false),
    ("Node.Path.basenameWithoutExt", "rt_path_basename_ext", 2, false),
    ("Node.Path.extname", "rt_path_extname", 1, false),
    ("Node.Path.sep", "rt_path_sep", 0, false),
    ("Node.Path.delimiter", "rt_path_delimiter", 0, false),
    ("Node.Path.parse", "rt_path_parse", 1, false),
    ("Node.Path.isAbsolute", "rt_path_is_absolute", 1, false),
    ("Node.Process.argv", "rt_process_argv", 0, false),
    ("Node.Process.cwd", "rt_process_cwd", 0, false),
    ("Node.Process.chdirImpl", "rt_process_chdir", 1, false),
    ("Node.Process.exitImpl", "rt_process_exit", 1, false),
    ("Node.Process.exit", "rt_process_exit_ok", 0, false),
    ("Node.Process.pid", "rt_process_pid", 0, false),
    ("Node.Process.platformStr", "rt_process_platform", 0, false),
];

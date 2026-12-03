//! Node's `path` and `process` modules, the `EventEmitter` that `Node.Stream` builds on, and `Data.JSDate`, which
//! `Node.FS.Stats`'s date accessors return.
use super::{Ext, LIB};

pub const EXT: &[Ext] = &[
    ("Node.Path.normalize", "rt_path_normalize", 1, false, LIB),
    ("Node.Path.concat", "rt_path_concat", 1, false, LIB),
    ("Node.Path.resolve", "rt_path_resolve", 2, false, LIB),
    ("Node.Path.relative", "rt_path_relative", 2, false, LIB),
    ("Node.Path.dirname", "rt_path_dirname", 1, false, LIB),
    ("Node.Path.basename", "rt_path_basename", 1, false, LIB),
    ("Node.Path.basenameWithoutExt", "rt_path_basename_ext", 2, false, LIB),
    ("Node.Path.extname", "rt_path_extname", 1, false, LIB),
    ("Node.Path.sep", "rt_path_sep", 0, false, LIB),
    ("Node.Path.delimiter", "rt_path_delimiter", 0, false, LIB),
    ("Node.Path.parse", "rt_path_parse", 1, false, LIB),
    ("Node.Path.isAbsolute", "rt_path_is_absolute", 1, false, LIB),
    ("Node.Process.argv", "rt_process_argv", 0, false, LIB),
    ("Node.Process.cwd", "rt_process_cwd", 0, false, LIB),
    ("Node.Process.chdirImpl", "rt_process_chdir", 1, false, LIB),
    ("Node.Process.exitImpl", "rt_process_exit", 1, false, LIB),
    ("Node.Process.exit", "rt_process_exit_ok", 0, false, LIB),
    ("Node.Process.pid", "rt_process_pid", 0, false, LIB),
    ("Node.Process.platformStr", "rt_process_platform", 0, false, LIB),
    ("Node.EventEmitter.new", "rt_ee_new", 0, false, LIB),
    ("Node.EventEmitter.unsafeOn", "rt_ee_on", 3, false, LIB),
    ("Node.EventEmitter.unsafeOff", "rt_ee_off", 3, false, LIB),
    ("Data.JSDate.toInstantImpl", "rt_date_to_instant", 3, false, LIB),
    ("Data.JSDate.fromInstant", "rt_date_from_instant", 1, false, LIB),
    ("Data.JSDate.isValid", "rt_date_is_valid", 1, false, LIB),
];

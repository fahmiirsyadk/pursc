//! `Pursc.IO`: the native IO surface, implemented in pursrt-ext's io.rs. Every call takes its result callback and its
//! error callback, and `Pursc.IO`'s PureScript half turns the pair into an `Aff`.
use super::Ext;

pub const EXT: &[Ext] = &[
    ("Pursc.IO.readFileFx", "rt_io_read_file", 3, false),
    ("Pursc.IO.writeFileFx", "rt_io_write_file", 4, false),
    ("Pursc.IO.appendFileFx", "rt_io_append_file", 4, false),
    ("Pursc.IO.listDirectoryFx", "rt_io_list_directory", 3, false),
    ("Pursc.IO.createDirectoryFx", "rt_io_create_directory", 3, false),
    ("Pursc.IO.createDirectoryRecursiveFx", "rt_io_create_directory_recursive", 3, false),
    ("Pursc.IO.removeFileFx", "rt_io_remove_file", 3, false),
    ("Pursc.IO.removeDirectoryFx", "rt_io_remove_directory", 3, false),
    ("Pursc.IO.renameFx", "rt_io_rename", 4, false),
    ("Pursc.IO.existsFx", "rt_io_exists", 3, false),
    ("Pursc.IO.writeStdoutFx", "rt_io_write_stdout", 3, false),
    ("Pursc.IO.writeStderrFx", "rt_io_write_stderr", 3, false),
    ("Pursc.IO.readStdinFx", "rt_io_read_stdin", 2, false),
    ("Pursc.IO.connectFx", "rt_io_connect", 4, false),
    ("Pursc.IO.sendFx", "rt_io_send", 4, false),
    ("Pursc.IO.receiveFx", "rt_io_receive", 4, false),
    ("Pursc.IO.closeSocketFx", "rt_io_close", 3, false),
    ("Pursc.IO.listenFx", "rt_io_listen", 3, false),
    ("Pursc.IO.listenerPortFx", "rt_io_listener_port", 3, false),
    ("Pursc.IO.acceptFx", "rt_io_accept", 3, false),
    ("Pursc.IO.closeListenerFx", "rt_io_close_listener", 3, false),
];

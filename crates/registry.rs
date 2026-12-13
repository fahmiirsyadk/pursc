macro_rules! tags {
    ($($(#[$doc:meta])* $name:ident = $value:literal)*) => {
        $($(#[$doc])* pub const $name: u64 = $value;)*
        pub const TAGS: &[(&str, u64)] = &[$((stringify!($name), $name)),*];
    };
}

macro_rules! labels {
    ($($name:ident = $n:literal $text:literal)*) => {
        pub mod label {
            $(pub const $name: u64 = ($n << 1) | 1;)*
            pub const ALL: &[(&str, u64)] = &[$(($text, $name)),*];
        }
    };
}

tags! {
    /// Closure cells `[rc | CLO | 1 + ncaptured][code address, raw][captured...]`.
    CLO = 0xFFFF
    /// Closure cells whose code also takes two arguments at once, for `rt_apply2`:
    /// `[rc | CLO2 | 2 + ncaptured][code address, raw][two-argument code address, raw][captured...]`.
    CLO2 = 0xFFF6
    /// Record cells `[rc | REC | 2n][label0, value0, label1, value1, ...]`; labels are immediates.
    REC = 0xFFFE
    /// One-byte string cells `[rc | STR | words][length in units, raw][capacity, raw][units, one byte each...]`.
    STR = 0xFFFD
    /// Two-byte string cells, the same layout with UTF-16 units.
    WSTR = 0xFFFB
    /// Array cells `[rc | ARR | 1 + len][len raw][elements...]`.
    ARR = 0xFFFC
    /// Boxed Numbers `[rc | NUM | 1][f64 bits, raw]`.
    NUM = 0xFFD0
    /// Buffer cells `[rc | BUF | 1 + bytes/8][byte length, raw][bytes...]`. The bytes are raw, never counted.
    BUF = 0xFFF3
    /// Buffer views `[rc | BUFV | 3][the BUF cell it views, counted][byte offset, raw][byte length, raw]`, made by `slice`.
    BUFV = 0xFFF5
    /// Mutable arrays: a buffer `[header][length, raw][capacity, raw][elements...]`, pointed at by a wrapper.
    STA = 0xFFF0
    /// The wrapper of a mutable array (see `STA`).
    STW = 0xFFF1
    LIST = 0xFFF2
    /// Lazy cells `[rc | LAZY | 2][thunk, BUSY or UNIT once evaluated][value]`, see lazy.rs.
    LAZY = 0xFFF4
    REF = 0xFFCF
    ERR = 0xFFD1
    FIBER = 0xFFD2
    PURE = 0xFFE0
    THROW = 0xFFE1
    CATCH = 0xFFE2
    SYNC = 0xFFE3
    ASYNC = 0xFFE4
    BIND = 0xFFE5
    BRACKET = 0xFFE6
    FORK = 0xFFE7
    CONS = 0xFFE8
    RESUME = 0xFFE9
    RELEASE = 0xFFEA
    FINALIZER = 0xFFEB
    FINALIZED = 0xFFEC
    JOIN = 0xFFED
    /// `Foreign.Object` cells: `STO` wraps a mutable `OBJ`; `OBJ` stores `[used, live, capacity, raw][k0, v0, ...][hash table, raw]`.
    STO = 0xFFB5
    OBJ = 0xFFB6
    /// `Data.String.Regex` cells, from fancy-regex, and the `par.rs` combinators' cells (see regex.rs and aff/par.rs).
    /// `EMIT` is used by `pursrt-ext` for `Node.EventEmitter` and file streams.
    EMIT = 0xFFB7
    REGEX = 0xFFB8
    PARMAP = 0xFFB9
    PARAPPLY = 0xFFBA
    PARALT = 0xFFBB
    SUPERVISOR = 0xFFBC
    SEQ = 0xFFBD
    BOX = 0xFFBE
    FORKED = 0xFFBF
}

labels! {
    RUN = 1 "run"
    KILL = 2 "kill"
    JOIN = 3 "join"
    IS_SUSPENDED = 4 "isSuspended"
    KILLED = 5 "killed"
    FAILED = 6 "failed"
    COMPLETED = 7 "completed"
    YES = 8 "yes"
    NO = 9 "no"
    VALUE = 10 "value"
    INDEX = 11 "index"
    BEFORE = 12 "before"
    AFTER = 13 "after"
    ROOT = 14 "root"
    DIR = 15 "dir"
    BASE = 16 "base"
    EXT = 17 "ext"
    NAME = 18 "name"
    ENCODING = 19 "encoding"
    RECURSIVE = 20 "recursive"
    FORCE = 21 "force"
    METHOD = 22 "method"
    PATH = 23 "path"
    QUERY = 24 "query"
    BODY = 25 "body"
    STATUS = 26 "status"
    HEADERS = 27 "headers"
    YEAR = 28 "year"
    MONTH = 29 "month"
    PID = 30 "pid"
    OUTPUT = 31 "output"
    STDOUT = 32 "stdout"
    STDERR = 33 "stderr"
    SIGNAL = 34 "signal"
    ERROR = 35 "error"
    CWD = 36 "cwd"
    ENV = 37 "env"
    INPUT = 38 "input"
    SHELL = 39 "shell"
    MULTILINE = 40 "multiline"
    IGNORE_CASE = 41 "ignoreCase"
    GLOBAL = 42 "global"
    DOT_ALL = 43 "dotAll"
    STICKY = 44 "sticky"
    UNICODE = 45 "unicode"
    FIBER = 46 "fiber"
    SUPERVISOR = 47 "supervisor"
    DAY = 48 "day"
    HOUR = 49 "hour"
    MINUTE = 50 "minute"
    SECOND = 51 "second"
    MILLISECOND = 52 "millisecond"
    HREF = 53 "href"
    PROTOCOL = 54 "protocol"
    USERNAME = 55 "username"
    PASSWORD = 56 "password"
    HOST = 57 "host"
    HOSTNAME = 58 "hostname"
    PORT = 59 "port"
    PATHNAME = 60 "pathname"
    SEARCH = 61 "search"
    HASH = 62 "hash"
    ORIGIN = 63 "origin"
}

/// The compiler numbers every other label from this value on. 30 to 39 are reserved for the exceptions and node area.
pub const DYNAMIC_LABELS: u64 = 64;

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() { return false }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] { return false }
        i += 1;
    }
    true
}

const fn distinct(table: &[(&str, u64)]) -> bool {
    let mut i = 0;
    while i < table.len() {
        let mut j = i + 1;
        while j < table.len() {
            if table[i].1 == table[j].1 || same(table[i].0, table[j].0) { return false }
            j += 1;
        }
        i += 1;
    }
    true
}

const _: () = assert!(distinct(TAGS), "duplicate tag");
const _: () = assert!(distinct(label::ALL), "duplicate label");

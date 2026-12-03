//! `Data.String.Regex` on fancy-regex, in pursrt's regex.rs. `LABELS` are the fixed labels of the `RegexFlagsRec` that
//! `flags` builds; the runtime reads them by these numbers.
use super::Ext;

pub const LABELS: [(&str, i64); 6] = [("multiline", 40), ("ignoreCase", 41), ("global", 42), ("dotAll", 43), ("sticky", 44), ("unicode", 45)];

pub const EXT: &[Ext] = &[
    ("Data.String.Regex.regexImpl", "rt_regex_new", 4, false),
    ("Data.String.Regex.source", "rt_regex_source", 1, false),
    ("Data.String.Regex.flagsImpl", "rt_regex_flags", 1, false),
    ("Data.String.Regex.showRegexImpl", "rt_regex_show", 1, false),
    ("Data.String.Regex.test", "rt_regex_test", 2, false),
    ("Data.String.Regex._match", "rt_regex_match", 4, false),
    ("Data.String.Regex.replace", "rt_regex_replace", 3, false),
    ("Data.String.Regex._replaceBy", "rt_regex_replace_by", 5, false),
    ("Data.String.Regex._search", "rt_regex_search", 4, false),
    ("Data.String.Regex.split", "rt_regex_split", 2, false),
];

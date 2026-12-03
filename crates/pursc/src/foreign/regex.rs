//! `Data.String.Regex` on fancy-regex, in pursrt's regex.rs. The labels of the `RegexFlagsRec` that `flags` builds
//! are the runtime registry's (see registry.rs).
use super::Ext;

pub const EXT: &[Ext] = &[
    ("Data.String.Regex.regexImpl", "rt_regex_new", 4, false, None),
    ("Data.String.Regex.source", "rt_regex_source", 1, false, None),
    ("Data.String.Regex.flagsImpl", "rt_regex_flags", 1, false, None),
    ("Data.String.Regex.showRegexImpl", "rt_regex_show", 1, false, None),
    ("Data.String.Regex.test", "rt_regex_test", 2, false, None),
    ("Data.String.Regex._match", "rt_regex_match", 4, false, None),
    ("Data.String.Regex.replace", "rt_regex_replace", 3, false, None),
    ("Data.String.Regex._replaceBy", "rt_regex_replace_by", 5, false, None),
    ("Data.String.Regex._search", "rt_regex_search", 4, false, None),
    ("Data.String.Regex.split", "rt_regex_split", 2, false, None),
];

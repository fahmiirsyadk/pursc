//! `Data.String.Regex` on fancy-regex, in pursrt's regex.rs. The labels of the `RegexFlagsRec` that `flags` builds
//! are the runtime registry's (see registry.rs).
use super::{rt, Foreign};

pub const EXT: &[Foreign] = &[
    rt("Data.String.Regex.regexImpl", "rt_regex_new", 4),
    rt("Data.String.Regex.source", "rt_regex_source", 1),
    rt("Data.String.Regex.flagsImpl", "rt_regex_flags", 1),
    rt("Data.String.Regex.showRegexImpl", "rt_regex_show", 1),
    rt("Data.String.Regex.test", "rt_regex_test", 2),
    rt("Data.String.Regex._match", "rt_regex_match", 4),
    rt("Data.String.Regex.replace", "rt_regex_replace", 3),
    rt("Data.String.Regex._replaceBy", "rt_regex_replace_by", 5),
    rt("Data.String.Regex._search", "rt_regex_search", 4),
    rt("Data.String.Regex.split", "rt_regex_split", 2),
];

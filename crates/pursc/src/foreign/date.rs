//! `Data.Date`, `Data.DateTime`, `Data.JSDate` and `Foreign.tagOf`: the calendar arithmetic and the JavaScript `Date`
//! in pursrt's date.rs. A `DateTime` is built from its parts, so `show` and the accessors need no runtime table.
use super::{rt, Foreign};

/// The fields of the date records that the `DateTime` and `JSDate` imports read. Each of those imports takes their
/// labels after its arguments, in this order (see `Foreign::labels`).
pub const RECORD_LABELS: &[&str] = &["year", "month", "day", "hour", "minute", "second", "millisecond"];


pub const EXT: &[Foreign] = &[
    rt("Data.Date.canonicalDateImpl", "rt_canonical_date", 4),
    rt("Data.Date.calcWeekday", "rt_calc_weekday", 3),
    rt("Data.Date.calcDiff", "rt_calc_diff", 6),
    rt("Data.DateTime.Instant.toDateTimeImpl", "rt_to_date_time", 2),
    rt("Data.DateTime.Instant.fromDateTimeImpl", "rt_from_date_time", 7),
    rt("Data.DateTime.calcDiff", "rt_date_time_diff", 2).labels(RECORD_LABELS),
    rt("Data.DateTime.adjustImpl", "rt_date_time_adjust", 4).labels(RECORD_LABELS),
    rt("Data.JSDate.toInstantImpl", "rt_date_to_instant", 3),
    rt("Data.JSDate.fromInstant", "rt_date_from_instant", 1),
    rt("Data.JSDate.isValid", "rt_date_is_valid", 1),
    rt("Data.JSDate.jsdate", "rt_jsdate", 1).labels(RECORD_LABELS),
    rt("Data.JSDate.jsdateLocal", "rt_jsdate_local", 1).labels(RECORD_LABELS),
    rt("Data.JSDate.dateMethod", "rt_date_method", 2),
    rt("Data.JSDate.dateMethodEff", "rt_date_method_eff", 2),
    rt("Data.JSDate.parse", "rt_date_parse", 1),
    rt("Data.JSDate.now", "rt_date_now", 0),
    rt("Data.JSDate.fromTime", "rt_date_from_time", 1),
    rt("Foreign.tagOf", "rt_foreign_tag_of", 1),
];

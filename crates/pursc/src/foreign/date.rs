//! `Data.Date`, `Data.DateTime`, `Data.JSDate` and `Foreign.tagOf`: the calendar arithmetic and the JavaScript `Date`
//! in pursrt's date.rs. A `DateTime` is built from its parts, so `show` and the accessors need no runtime table.
use super::Ext;

/// The fields of the date records that the `DateTime` and `JSDate` imports read. Each of those imports takes their
/// labels after its arguments, in this order (see `super::labels`).
pub const RECORD_LABELS: &[&str] = &["year", "month", "day", "hour", "minute", "second", "millisecond"];

/// The imports that read a date record.
pub const READS_RECORD: &[&str] = &["Data.DateTime.calcDiff", "Data.DateTime.adjustImpl", "Data.JSDate.jsdate", "Data.JSDate.jsdateLocal"];

pub const EXT: &[Ext] = &[
    ("Data.Date.canonicalDateImpl", "rt_canonical_date", 4, false, None),
    ("Data.Date.calcWeekday", "rt_calc_weekday", 3, false, None),
    ("Data.Date.calcDiff", "rt_calc_diff", 6, false, None),
    ("Data.DateTime.Instant.toDateTimeImpl", "rt_to_date_time", 2, false, None),
    ("Data.DateTime.Instant.fromDateTimeImpl", "rt_from_date_time", 7, false, None),
    ("Data.DateTime.calcDiff", "rt_date_time_diff", 2, false, None),
    ("Data.DateTime.adjustImpl", "rt_date_time_adjust", 4, false, None),
    ("Data.JSDate.toInstantImpl", "rt_date_to_instant", 3, false, None),
    ("Data.JSDate.fromInstant", "rt_date_from_instant", 1, false, None),
    ("Data.JSDate.isValid", "rt_date_is_valid", 1, false, None),
    ("Data.JSDate.jsdate", "rt_jsdate", 1, false, None),
    ("Data.JSDate.jsdateLocal", "rt_jsdate_local", 1, false, None),
    ("Data.JSDate.dateMethod", "rt_date_method", 2, false, None),
    ("Data.JSDate.dateMethodEff", "rt_date_method_eff", 2, false, None),
    ("Data.JSDate.parse", "rt_date_parse", 1, false, None),
    ("Data.JSDate.now", "rt_date_now", 0, false, None),
    ("Data.JSDate.fromTime", "rt_date_from_time", 1, false, None),
    ("Foreign.tagOf", "rt_foreign_tag_of", 1, false, None),
];

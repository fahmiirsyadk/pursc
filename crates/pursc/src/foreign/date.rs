//! `Data.Date` and `Data.DateTime`: the calendar arithmetic in pursrt's date.rs. A `DateTime` is built from its
//! parts, so `show` and the accessors need no runtime table.
use super::Ext;

pub const EXT: &[Ext] = &[
    ("Data.Date.canonicalDateImpl", "rt_canonical_date", 4, false, None),
    ("Data.Date.calcWeekday", "rt_calc_weekday", 3, false, None),
    ("Data.Date.calcDiff", "rt_calc_diff", 6, false, None),
    ("Data.DateTime.Instant.toDateTimeImpl", "rt_to_date_time", 2, false, None),
    ("Data.DateTime.Instant.fromDateTimeImpl", "rt_from_date_time", 7, false, None),
];

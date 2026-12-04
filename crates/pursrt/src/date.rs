//! `Data.Date` and `Data.DateTime`: the calendar arithmetic that `DateTime` values need. A date is normalised as
//! JavaScript's `Date.UTC` normalises it, so month 13 or day 32 rolls into the next month or year, and `toDateTime`
//! splits an instant into its UTC parts. The algorithms are the civil-from-days pair, which are exact over the whole
//! range of an Int.
use crate::registry::NUM;
use crate::{rt_alloc, rt_apply};

/// Days since 1970-01-01 of the civil date `y-m-d`, after normalising it.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let m0 = m - 1;
    let y = y + m0.div_euclid(12);
    let m = m0.rem_euclid(12) + 1;
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The civil date `(year, month, day)` of `z` days since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn int_of(v: u64) -> i64 { (v as i64) >> 1 }

fn tagged(n: i64) -> u64 { ((n << 1) | 1) as u64 }

/// Applies a curried function to its arguments in turn, as generated code does for a saturated call.
unsafe fn apply_all(f: u64, args: &[u64]) -> u64 {
    crate::inc(f);
    let mut v = f;
    for &a in args { v = rt_apply(v, a) }
    v
}

/// `Data.Date.canonicalDateImpl ctor y m d`: the date `y-m-d`, normalised.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_canonical_date(ctor: u64, y: u64, m: u64, d: u64) -> u64 {
    let (y, m, d) = civil_from_days(days_from_civil(int_of(y), int_of(m), int_of(d)));
    apply_all(ctor, &[tagged(y), tagged(m), tagged(d)])
}

/// `Data.DateTime.Instant.toDateTimeImpl ctor instant`: the UTC parts of an instant, in milliseconds.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_to_date_time(ctor: u64, instant: u64) -> u64 {
    let ms = f64::from_bits(*(instant as *const u64).add(1));
    let total = if ms.is_finite() { ms.floor() as i64 } else { 0 };
    let days = total.div_euclid(86_400_000);
    let rest = total.rem_euclid(86_400_000);
    let (y, mo, d) = civil_from_days(days);
    let parts = [y, mo, d, rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60, rest % 1000];
    apply_all(ctor, &parts.map(tagged))
}

/// `Data.DateTime.Instant.fromDateTimeImpl y m d h mi s ms`: the instant, in milliseconds.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_from_date_time(y: u64, mo: u64, d: u64, h: u64, mi: u64, s: u64, ms: u64) -> u64 {
    let days = days_from_civil(int_of(y), int_of(mo), int_of(d));
    let total = days * 86_400_000 + int_of(h) * 3_600_000 + int_of(mi) * 60_000 + int_of(s) * 1000 + int_of(ms);
    let p = rt_alloc(NUM, 1);
    *p.add(1) = (total as f64).to_bits();
    p as u64
}

/// `Data.Date.calcWeekday y m d`: the day of the week, Sunday 0.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_calc_weekday(y: u64, m: u64, d: u64) -> u64 {
    tagged((days_from_civil(int_of(y), int_of(m), int_of(d)) + 4).rem_euclid(7))
}

/// `Data.Date.calcDiff y1 m1 d1 y2 m2 d2`: the milliseconds from the second date to the first.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_calc_diff(y1: u64, m1: u64, d1: u64, y2: u64, m2: u64, d2: u64) -> u64 {
    let (a, b) = (days_from_civil(int_of(y1), int_of(m1), int_of(d1)), days_from_civil(int_of(y2), int_of(m2), int_of(d2)));
    let p = rt_alloc(NUM, 1);
    *p.add(1) = (((a - b) * 86_400_000) as f64).to_bits();
    p as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_roundtrip_and_normalization() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        for (y, m, d) in [(1970, 1, 1), (1969, 12, 31), (2000, 2, 29), (1900, 3, 1), (2024, 2, 29), (0, 1, 1)] {
            assert_eq!(civil_from_days(days_from_civil(y, m, d)), (y, m, d));
        }
        assert_eq!(civil_from_days(days_from_civil(2024, 13, 1)), (2025, 1, 1));
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 30)), (2024, 3, 1));
    }
}

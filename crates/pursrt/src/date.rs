//! `Data.Date`, `Data.DateTime` and `Data.JSDate`: the calendar arithmetic that `DateTime` values need, and the
//! JavaScript `Date` object, which is a boxed millisecond Number. A date is normalised as JavaScript's `Date.UTC`
//! normalises it, so month 13 or day 32 rolls into the next month or year, and `toDateTime` splits an instant into
//! its UTC parts. The algorithms are the civil-from-days pair, which are exact over the whole range of an Int. Local
//! time is the C library's, so the process time zone (`TZ`) applies as it does to Node.
use crate::effect::{cap, effect};
use crate::number::{boxed, num};
use crate::registry::{ARR, CLO, NUM, REC, STR, WSTR};
use crate::string::{new_str, text, throw};
use crate::{field, rt_alloc, rt_apply, FALSE, TRUE};
use std::ffi::CStr;
use std::time::{SystemTime, UNIX_EPOCH};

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

const DAY: i128 = 86_400_000;
/// 100,000,000 days either side of the epoch: the largest time value a `Date` holds.
const MAX_TIME: i128 = 8_640_000_000_000_000;

/// A time value in milliseconds, where `None` is NaN, the invalid date.
type Time = Option<i128>;

/// `TimeClip` of a Number: its integer part, or NaN beyond `MAX_TIME`.
fn time_clip(x: f64) -> Time { (x.is_finite() && x.abs() <= MAX_TIME as f64).then(|| x.trunc() as i128) }

fn clip(t: Option<i128>) -> Time { t.filter(|t| (-MAX_TIME..=MAX_TIME).contains(t)) }

/// The Number a `Date` holds for a time value.
fn js(t: Time) -> f64 { t.map_or(f64::NAN, |t| t as f64) }

/// The components `[year, month from 0, day, hour, minute, second, millisecond]` as `Date.UTC` takes them before
/// `TimeClip`: each is truncated, and a year from 0 to 99 stands for 1900 plus that year.
fn make_time(c: [f64; 7]) -> Option<i128> {
    if c.iter().any(|x| !x.is_finite() || x.abs() > 1e15) { return None }
    let [y, mo, d, h, mi, s, ms] = c.map(|x| x.trunc() as i128);
    let year = if (0..100).contains(&y) { y + 1900 } else { y };
    let days = days_from_civil(year as i64, mo as i64 + 1, d as i64) as i128;
    Some(days * DAY + h * 3_600_000 + mi * 60_000 + s * 1000 + ms)
}

/// `Date.UTC` of the components, or the local time they name when `local`, both clipped.
fn to_utc(t: Option<i128>, local: bool) -> Time { clip(t.map(|t| if local { utc_from_local(t) } else { t })) }

/// The components as the `Date` constructor (local time when `local`) or `Date.UTC` builds them. A year from 0 to 99
/// is then set as `setFullYear` sets it, which starts from the epoch when the date is invalid.
fn create(c: [f64; 7], local: bool) -> Time {
    let t = to_utc(make_time(c), local);
    if !(0.0..100.0).contains(&c[0]) { return t }
    let base = match t {
        Some(t) => if local { t + zone_at(t).0 } else { t },
        None => 0,
    };
    let (_, mo, d) = civil_from_days(base.div_euclid(DAY) as i64);
    to_utc(Some(days_from_civil(c[0].trunc() as i64, mo, d) as i128 * DAY + base.rem_euclid(DAY)), local)
}

/// `UTC(t)` for a local time: the earlier instant when the local time occurs twice, and when it does not occur, the
/// one the offset from before the change gives, as ECMAScript defines them.
fn utc_from_local(local: i128) -> i128 {
    let (before, after) = (zone_at(local - DAY).0, zone_at(local + DAY).0);
    [before, after].into_iter().map(|o| local - o).filter(|&t| zone_at(t).0 == local - t).min().unwrap_or(local - before)
}

/// The offset of the process time zone from UTC at `t` ms, in ms, and the zone's abbreviation.
fn zone_at(t: i128) -> (i128, String) {
    let secs = t.div_euclid(1000) as libc::time_t;
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&secs, &mut tm).is_null() { return (0, String::new()) }
        let abbr = CStr::from_ptr(tm.tm_zone).to_string_lossy().into_owned();
        (tm.tm_gmtoff as i128 * 1000, abbr)
    }
}

#[derive(Clone, Copy)]
struct Fields { year: i64, month: i64, day: i64, weekday: i64, hour: i64, minute: i64, second: i64, millis: i64 }

/// The calendar fields of a time value; the caller says whether it is local time or UTC.
fn fields(t: i128) -> Fields {
    let days = t.div_euclid(DAY) as i64;
    let rest = t.rem_euclid(DAY) as i64;
    let (year, month, day) = civil_from_days(days);
    Fields { year, month: month - 1, day, weekday: (days + 4).rem_euclid(7), hour: rest / 3_600_000, minute: rest / 60_000 % 60, second: rest / 1000 % 60, millis: rest % 1000 }
}

/// The field a `getX` or `getUTCX` method reads, and whether the method is local.
fn getter(name: &str) -> Option<(bool, fn(Fields) -> i64)> {
    let (local, field) = match name.strip_prefix("getUTC") {
        Some(f) => (false, f),
        None => (true, name.strip_prefix("get")?),
    };
    let get: fn(Fields) -> i64 = match field {
        "FullYear" => |f| f.year,
        "Month" => |f| f.month,
        "Date" => |f| f.day,
        "Day" => |f| f.weekday,
        "Hours" => |f| f.hour,
        "Minutes" => |f| f.minute,
        "Seconds" => |f| f.second,
        "Milliseconds" => |f| f.millis,
        _ => return None,
    };
    Some((local, get))
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn year_text(y: i64) -> String { format!("{}{:04}", if y < 0 { "-" } else { "" }, y.abs()) }

fn gmt(off: i128) -> String {
    let m = off.abs() / 60_000;
    format!("GMT{}{:02}{:02}", if off < 0 { '-' } else { '+' }, m / 60, m % 60)
}

/// The long zone name ICU gives an abbreviation in English, which Node prints in `toString`. A zone without one is
/// shown by its offset, as ICU shows it.
fn zone_name(abbr: &str, off: i128) -> String {
    let name = match abbr {
        "UTC" => "Coordinated Universal Time",
        "GMT" => "Greenwich Mean Time",
        "WIB" => "Western Indonesia Time",
        "WITA" => "Central Indonesia Time",
        "WIT" => "Eastern Indonesia Time",
        "JST" => "Japan Standard Time",
        "KST" => "Korean Standard Time",
        "EST" => "Eastern Standard Time",
        "EDT" => "Eastern Daylight Time",
        "PST" => "Pacific Standard Time",
        "PDT" => "Pacific Daylight Time",
        "CET" => "Central European Standard Time",
        "CEST" => "Central European Summer Time",
        "BST" => "British Summer Time",
        _ => {
            let m = off.abs() / 60_000;
            return format!("GMT{}{:02}:{:02}", if off < 0 { '-' } else { '+' }, m / 60, m % 60);
        }
    };
    name.to_string()
}

/// The text of a `toString` family method for the time `t`.
fn date_text(name: &str, t: i128) -> String {
    let (off, abbr) = zone_at(t);
    let (local, utc) = (fields(t + off), fields(t));
    let date = format!("{} {} {:02} {}", WEEKDAYS[local.weekday as usize], MONTHS[local.month as usize], local.day, year_text(local.year));
    let time = format!("{:02}:{:02}:{:02}", local.hour, local.minute, local.second);
    let zone = format!("{} ({})", gmt(off), zone_name(&abbr, off));
    match name {
        "toDateString" => date,
        "toTimeString" => format!("{time} {zone}"),
        "toUTCString" => format!(
            "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
            WEEKDAYS[utc.weekday as usize], utc.day, MONTHS[utc.month as usize], year_text(utc.year), utc.hour, utc.minute, utc.second
        ),
        _ => format!("{date} {time} {zone}"),
    }
}

/// `toISOString`: the extended format, with a signed six-digit year outside 0 to 9999.
fn iso_text(t: i128) -> String {
    let f = fields(t);
    let year = if (0..=9999).contains(&f.year) { format!("{:04}", f.year) } else { format!("{}{:06}", if f.year < 0 { '-' } else { '+' }, f.year.abs()) };
    format!("{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", f.month + 1, f.day, f.hour, f.minute, f.second, f.millis)
}

/// The result of `date[name]()` for a date with time value `t`: a Number, or a String for the `toString` family.
unsafe fn method(name: &str, t: Time) -> u64 {
    match name {
        "getTime" => boxed(js(t)),
        "getTimezoneOffset" => boxed(t.map_or(f64::NAN, |t| (-zone_at(t).0 / 60_000) as f64)),
        "toISOString" => match t {
            Some(t) => new_str(&[iso_text(t).as_bytes()]),
            None => throw("Invalid time value"),
        },
        "toString" | "toDateString" | "toTimeString" | "toUTCString" => match t {
            Some(t) => new_str(&[date_text(name, t).as_bytes()]),
            None => new_str(&[b"Invalid Date"]),
        },
        _ => match getter(name) {
            Some((local, get)) => boxed(t.map_or(f64::NAN, |t| get(fields(if local { t + zone_at(t).0 } else { t })) as f64)),
            None => throw(&format!("date[{name}] is not a function")),
        },
    }
}

/// The time value of a Date cell.
unsafe fn date_time(date: u64) -> Time { time_clip(num(date)) }

/// The components of a record, read by the labels the compiler passes after the arguments.
unsafe fn num_parts(r: u64, l: &[u64; 7]) -> [f64; 7] { l.map(|x| num(field(r, x))) }

/// The components of a `DateRec`, with its month from 1 turned into one from 0 as `Date.UTC` takes it.
unsafe fn rec_parts(r: u64, l: &[u64; 7]) -> [f64; 7] {
    let mut c = l.map(|x| int_of(field(r, x)) as f64);
    c[1] -= 1.0;
    c
}

/// `Data.DateTime.calcDiff rec1 rec2`: the milliseconds from `rec2` to `rec1`, each taken as UTC.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_time_diff(rec1: u64, rec2: u64, year: u64, month: u64, day: u64, hour: u64, minute: u64, second: u64, millisecond: u64) -> u64 {
    let l = [year, month, day, hour, minute, second, millisecond];
    boxed(js(create(rec_parts(rec1, &l), false)) - js(create(rec_parts(rec2, &l), false)))
}

/// `Data.DateTime.adjustImpl just nothing offset rec`: `rec` moved by `offset` ms, or `nothing` when out of range.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_time_adjust(just: u64, nothing: u64, offset: u64, rec: u64, year: u64, month: u64, day: u64, hour: u64, minute: u64, second: u64, millisecond: u64) -> u64 {
    let l = [year, month, day, hour, minute, second, millisecond];
    let Some(t) = time_clip(js(create(rec_parts(rec, &l), false)) + num(offset)) else {
        crate::inc(nothing);
        return nothing;
    };
    let f = fields(t);
    let values = [f.year, f.month + 1, f.day, f.hour, f.minute, f.second, f.millis];
    let r = rt_alloc(REC, 14);
    for (i, (&label, value)) in l.iter().zip(values).enumerate() {
        *r.add(1 + 2 * i) = label;
        *r.add(2 + 2 * i) = tagged(value);
    }
    crate::inc(just);
    rt_apply(just, r as u64)
}

/// `Data.JSDate.jsdate parts`: the UTC date of the components.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_jsdate(parts: u64, year: u64, month: u64, day: u64, hour: u64, minute: u64, second: u64, millisecond: u64) -> u64 {
    boxed(js(create(num_parts(parts, &[year, month, day, hour, minute, second, millisecond]), false)))
}

/// `Data.JSDate.jsdateLocal parts`: the date of the components in the process time zone, as an Effect.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_jsdate_local(parts: u64, year: u64, month: u64, day: u64, hour: u64, minute: u64, second: u64, millisecond: u64) -> u64 {
    effect(jsdate_local_code, &[parts, year, month, day, hour, minute, second, millisecond])
}

extern "C-unwind" fn jsdate_local_code(f: u64, _: u64) -> u64 {
    unsafe {
        let l: [u64; 7] = std::array::from_fn(|i| cap(f, i + 1));
        boxed(js(create(num_parts(cap(f, 0), &l), true)))
    }
}

/// `Data.JSDate.dateMethod method date`: the result of the named method, which the library's methods all are.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_method(name: u64, date: u64) -> u64 { method(&text(name), date_time(date)) }

/// `Data.JSDate.dateMethodEff method date`: the same method, run when the Effect is.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_method_eff(name: u64, date: u64) -> u64 { effect(date_method_code, &[name, date]) }

extern "C-unwind" fn date_method_code(f: u64, _: u64) -> u64 { unsafe { method(&text(cap(f, 0)), date_time(cap(f, 1))) } }

/// `Data.JSDate.parse s`: the date a string names, as an Effect.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_parse(s: u64) -> u64 { effect(parse_code, &[s]) }

extern "C-unwind" fn parse_code(f: u64, _: u64) -> u64 { unsafe { boxed(js(parse(&text(cap(f, 0))))) } }

/// `Data.JSDate.now`: the current time, as an Effect.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_now() -> u64 { effect(now_code, &[]) }

extern "C-unwind" fn now_code(_: u64, _: u64) -> u64 {
    unsafe { boxed(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis()) as f64) }
}

/// `Data.JSDate.fromTime time`: the date of a number of milliseconds.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_from_time(time: u64) -> u64 { boxed(js(time_clip(num(time)))) }

/// `Data.JSDate.fromInstant instant`: an instant is already the millisecond Number a date holds.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_from_instant(instant: u64) -> u64 { crate::inc(instant); instant }

/// `Data.JSDate.toInstantImpl just nothing date`: the milliseconds of a valid date, else `nothing`.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_to_instant(just: u64, nothing: u64, date: u64) -> u64 {
    let ms = num(date);
    if ms.is_nan() {
        crate::inc(nothing);
        nothing
    } else {
        crate::inc(just);
        rt_apply(just, boxed(ms))
    }
}

#[no_mangle]
pub unsafe extern "C-unwind" fn rt_date_is_valid(date: u64) -> u64 { if num(date).is_nan() { FALSE } else { TRUE } }

/// `Foreign.tagOf v`: the class `Object.prototype.toString` names for the value. A Number, an Int and a Boolean are
/// all immediates or Number cells here, so they all report `Number` except through their cells.
#[no_mangle]
pub unsafe extern "C-unwind" fn rt_foreign_tag_of(v: u64) -> u64 {
    let name: &[u8] = if v & 1 == 1 {
        b"Number"
    } else {
        match crate::tag(v as *mut u64) {
            NUM => b"Number",
            STR | WSTR => b"String",
            ARR => b"Array",
            CLO => b"Function",
            _ => b"Object",
        }
    };
    new_str(&[name])
}

/// `Date.parse`: the ES date time string format, else the forms `legacy` reads.
fn parse(s: &str) -> Time { parse_iso(s).unwrap_or_else(|| parse_legacy(s)) }

fn digits(b: &[u8], i: &mut usize, n: usize) -> Option<i64> {
    let d = b.get(*i..*i + n)?;
    if !d.iter().all(u8::is_ascii_digit) { return None }
    *i += n;
    Some(d.iter().fold(0, |v, &c| v * 10 + (c - b'0') as i64))
}

fn eat(b: &[u8], i: &mut usize, c: u8) -> bool {
    let hit = b.get(*i) == Some(&c);
    *i += hit as usize;
    hit
}

/// The ES date time string: `±YYYYYY` or `YYYY`, then optional `-MM-DD`, then `THH:mm`, `:ss`, `.sss` and a zone of
/// `Z` or `±HH:mm`. A date without a time is UTC, and a time without a zone is local. `None` when the string is not
/// in this format at all.
fn parse_iso(s: &str) -> Option<Time> {
    let (b, mut i) = (s.as_bytes(), 0);
    let year = match b.first()? {
        sign @ (b'+' | b'-') => {
            i = 1;
            let y = digits(b, &mut i, 6)?;
            if *sign == b'-' { -y } else { y }
        }
        _ => digits(b, &mut i, 4)?,
    };
    let (mut month, mut day) = (1, 1);
    if eat(b, &mut i, b'-') {
        month = digits(b, &mut i, 2)?;
        if eat(b, &mut i, b'-') { day = digits(b, &mut i, 2)? }
    }
    let (mut h, mut mi, mut sec, mut ms) = (0, 0, 0, 0);
    let has_time = matches!(b.get(i), Some(b'T' | b't' | b' '));
    if has_time {
        i += 1;
        h = digits(b, &mut i, 2)?;
        if !eat(b, &mut i, b':') { return None }
        mi = digits(b, &mut i, 2)?;
        if eat(b, &mut i, b':') {
            sec = digits(b, &mut i, 2)?;
            if eat(b, &mut i, b'.') {
                let start = i;
                while b.get(i).is_some_and(u8::is_ascii_digit) { i += 1 }
                if i == start { return None }
                ms = format!("{:0<3}", &s[start..i])[..3].parse().ok()?;
            }
        }
    }
    let offset = if eat(b, &mut i, b'Z') {
        Some(0)
    } else if matches!(b.get(i), Some(b'+' | b'-')) {
        let sign = if b[i] == b'-' { -1 } else { 1 };
        i += 1;
        let oh = digits(b, &mut i, 2)?;
        if !eat(b, &mut i, b':') { return None }
        Some(sign * (oh * 60 + digits(b, &mut i, 2)?) as i128 * 60_000)
    } else {
        None
    };
    if i != b.len() { return None }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || h > 24 || mi > 59 || sec > 59 || (h == 24 && mi + sec + ms > 0) {
        return Some(None);
    }
    let local = days_from_civil(year, month, day) as i128 * DAY + (((h * 60 + mi) * 60 + sec) * 1000 + ms) as i128;
    Some(clip(Some(match offset {
        Some(o) => local - o,
        None if has_time => utc_from_local(local),
        None => local,
    })))
}

const MONTH_NAMES: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAY_NAMES: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
/// The zones a legacy date may name, in hours.
const ZONES: [(&str, i128); 12] = [("ut", 0), ("utc", 0), ("gmt", 0), ("z", 0), ("est", -5), ("edt", -4), ("cst", -6), ("cdt", -5), ("mst", -7), ("mdt", -6), ("pst", -8), ("pdt", -7)];

/// A zone offset of `+hhmm` or `-hh:mm`, in ms.
fn offset_of(s: &str) -> Option<i128> {
    let sign = match s.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let d: String = s[1..].chars().filter(|&c| c != ':').collect();
    if d.len() != 4 || !d.bytes().all(|c| c.is_ascii_digit()) { return None }
    let v: i128 = d.parse().ok()?;
    Some(sign * ((v / 100) * 60 + v % 100) * 60_000)
}

/// A `hh:mm`, `hh:mm:ss` or `hh:mm:ss.sss` time as (hour, minute, second, millisecond).
fn legacy_time(tok: &str) -> Option<[i64; 4]> {
    let (hms, frac) = tok.split_once('.').unwrap_or((tok, ""));
    let v: Vec<i64> = hms.split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let ms = format!("{frac:0<3}")[..3].parse().ok()?;
    match v[..] {
        [h, m] => Some([h, m, 0, ms]),
        [h, m, s] => Some([h, m, s, ms]),
        _ => None,
    }
}

/// The forms V8 reads outside the ES format, such as `Thu, 01 Jan 1970 00:00:00 GMT-0400`, `Jan 1 1970 10:00 PM`,
/// `1/1/1970` and the output of `toString`. Parenthesized comments are skipped, and a time without a zone is local.
fn parse_legacy(s: &str) -> Time {
    let clean: String = s
        .split('(')
        .enumerate()
        .map(|(k, part)| match (k, part.split_once(')')) {
            (0, _) => part,
            (_, Some((_, rest))) => rest,
            _ => "",
        })
        .collect();
    let (mut month, mut nums, mut slash, mut time, mut zone, mut pm) = (None, vec![], None, None, None, None);
    for tok in clean.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty()) {
        let lower = tok.to_ascii_lowercase();
        if lower == "am" || lower == "pm" {
            pm = Some(lower == "pm");
        } else if tok.contains(':') {
            time = Some(legacy_time(tok)?);
        } else if tok.contains('/') {
            let p: Vec<i64> = tok.split('/').map(|p| p.parse().ok()).collect::<Option<_>>()?;
            slash = Some(<[i64; 3]>::try_from(p).ok()?);
        } else if tok.bytes().all(|c| c.is_ascii_digit()) {
            nums.push((tok.parse::<i64>().ok()?, tok.len()));
        } else if let Some((_, h)) = ZONES.iter().find(|(n, _)| *n == lower) {
            zone = Some(h * 3_600_000);
        } else if let Some(o) = ZONES.iter().filter_map(|(n, _)| lower.strip_prefix(n)).find_map(offset_of) {
            zone = Some(o);
        } else if let Some(o) = offset_of(&lower) {
            zone = Some(o);
        } else if let Some(m) = MONTH_NAMES.iter().position(|m| lower.starts_with(m)) {
            month = Some(m as i64 + 1);
        } else if !DAY_NAMES.iter().any(|d| lower.starts_with(d)) {
            return None;
        }
    }
    let (year, mo, day) = match (slash, month) {
        (Some([m, d, y]), _) => (y, m, d),
        (None, Some(m)) => match nums[..] {
            [(a, la), (b, _)] => if la >= 3 { (a, m, b) } else { (b, m, a) },
            _ => return None,
        },
        _ => return None,
    };
    let [h, mi, sec, ms] = time.unwrap_or([0; 4]);
    let h = match pm {
        Some(true) if h < 12 => h + 12,
        Some(false) if h == 12 => 0,
        _ => h,
    };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&day) || h > 24 || mi > 59 || sec > 59 {
        return None;
    }
    let local = days_from_civil(year, mo, day) as i128 * DAY + (((h * 60 + mi) * 60 + sec) * 1000 + ms) as i128;
    clip(Some(match zone {
        Some(z) => local - z,
        None => utc_from_local(local),
    }))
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

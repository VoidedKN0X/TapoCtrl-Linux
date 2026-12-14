// SPDX-License-Identifier: GPL-3.0-only
//! The energy graphs (EnergyHistory.kt, EnergyCsv.kt), read-only: today by the hour, the last 7 and
//! 30 days by the day and the last 12 months by the month, from the plug's own memory
//! (get_energy_data; on older firmware the history lists in get_energy_usage).

use serde_json::{Value, json};

use super::{Caller, ReadOnly, TResult, TapoError, methods};

/// A calendar date (the device's local date), with the little arithmetic the graphs need.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    pub fn new(year: i32, month: u32, day: u32) -> Self {
        Self { year, month, day }
    }
    /// Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    pub fn days(&self) -> i64 {
        let y = self.year as i64 - if self.month <= 2 { 1 } else { 0 };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let m = self.month as i64;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + self.day as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe - 719468
    }
    pub fn from_days(z: i64) -> Self {
        let z = z + 719468;
        let era = if z >= 0 { z } else { z - 146096 } / 146097;
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let y = (yoe + era * 400 + if m <= 2 { 1 } else { 0 }) as i32;
        Self { year: y, month: m, day: d }
    }
    pub fn plus_days(&self, n: i64) -> Self {
        Self::from_days(self.days() + n)
    }
    pub fn plus_months(&self, n: i64) -> Self {
        let total = self.year as i64 * 12 + (self.month as i64 - 1) + n;
        let (y, m) = (total.div_euclid(12) as i32, (total.rem_euclid(12) + 1) as u32);
        let dim = Date::new(y, m, 1).days_in_month();
        Self { year: y, month: m, day: self.day.min(dim) }
    }
    pub fn days_in_month(&self) -> u32 {
        (Date::new(self.year, self.month, 1).plus_months_raw(1).days() - Date::new(self.year, self.month, 1).days()) as u32
    }
    fn plus_months_raw(&self, n: i64) -> Self {
        let total = self.year as i64 * 12 + (self.month as i64 - 1) + n;
        Self { year: total.div_euclid(12) as i32, month: (total.rem_euclid(12) + 1) as u32, day: 1 }
    }
    pub fn first_of_month(&self) -> Self {
        Self { day: 1, ..*self }
    }
    /// Midnight of this date in seconds, as if UTC (what the open-source Tapo clients send).
    pub fn seconds(&self) -> i64 {
        self.days() * 86400
    }
    /// 1 = Monday … 7 = Sunday.
    #[cfg(test)]
    pub fn weekday(&self) -> u32 {
        ((self.days() + 3).rem_euclid(7) + 1) as u32
    }
}

/// A date and an hour (bars start on whole hours).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    pub date: Date,
    pub hour: u32,
}

impl DateTime {
    pub fn at(date: Date, hour: u32) -> Self {
        Self { date, hour }
    }
    pub fn plus_hours(&self, n: i64) -> Self {
        let t = self.date.days() * 24 + self.hour as i64 + n;
        Self { date: Date::from_days(t.div_euclid(24)), hour: t.rem_euclid(24) as u32 }
    }
    /// The phone's local time now.
    pub fn now() -> Self {
        let n = gtk::glib::DateTime::now_local().ok();
        match n {
            Some(n) => Self { date: Date::new(n.year(), n.month() as u32, n.day_of_month() as u32), hour: n.hour() as u32 },
            None => Self { date: Date::new(2026, 1, 1), hour: 0 },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Today,
    Week,
    Month,
    Year,
}

impl Range {
    pub const ALL: [Range; 4] = [Range::Today, Range::Week, Range::Month, Range::Year];
    pub fn key(&self) -> &'static str {
        match self {
            Range::Today => "today",
            Range::Week => "week",
            Range::Month => "month",
            Range::Year => "year",
        }
    }
}

/// One bar: where it starts, and its energy in Wh (None: no data).
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub start: DateTime,
    pub wh: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub range: Range,
    pub bars: Vec<Bar>,
}

impl Series {
    pub fn total_wh(&self) -> f64 {
        self.bars.iter().map(|b| b.wh.unwrap_or(0.0)).sum()
    }
    pub fn peak(&self) -> Option<&Bar> {
        self.bars.iter().filter(|b| b.wh.is_some()).fold(None, |best: Option<&Bar>, b| match best {
            Some(x) if x.wh >= b.wh => Some(x),
            _ => Some(b),
        })
    }
    pub fn has_data(&self) -> bool {
        self.bars.iter().any(|b| b.wh.unwrap_or(0.0) > 0.0)
    }
}

pub const HOURLY: i64 = 60;
pub const DAILY: i64 = 1440;
pub const MONTHLY: i64 = 43200;
/// At most this many values are read from one answer.
pub const MAX_VALUES: usize = 9000;

/// One get_energy_data request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub start: Date,
    pub end: Date,
    pub interval: i64,
}

impl Request {
    pub fn params(&self) -> Value {
        json!({"start_timestamp": self.start.seconds(), "end_timestamp": self.end.seconds(), "interval": self.interval})
    }
    /// When value number `i` of the answer starts.
    pub fn slot(&self, i: usize) -> DateTime {
        match self.interval {
            HOURLY => DateTime::at(self.start, 0).plus_hours(i as i64),
            DAILY => DateTime::at(self.start.plus_days(i as i64), 0),
            _ => DateTime::at(self.start.plus_months(i as i64), 0),
        }
    }
}

pub fn quarter_start(d: Date) -> Date {
    Date::new(d.year, ((d.month - 1) / 3) * 3 + 1, 1)
}

/// The requests for one graph, ending `today`.
pub fn requests(range: Range, today: Date) -> Vec<Request> {
    match range {
        Range::Today => vec![Request { start: today, end: today, interval: HOURLY }],
        Range::Week => vec![Request { start: today.plus_days(-6), end: today, interval: HOURLY }],
        Range::Month => {
            let mut starts = vec![quarter_start(today.plus_days(-29)), quarter_start(today)];
            starts.dedup();
            starts.into_iter().map(|s| Request { start: s, end: s, interval: DAILY }).collect()
        }
        Range::Year => {
            let earliest = Date::new(today.plus_months(-11).year, 1, 1);
            [Date::new(today.year - 1, 1, 1), Date::new(today.year, 1, 1)].into_iter().filter(|d| *d >= earliest).map(|s| Request { start: s, end: s, interval: MONTHLY }).collect()
        }
    }
}

/// The Wh values of a get_energy_data answer ("data": [...]); bad or negative values are gaps.
pub fn parse_data(r: &Value) -> Vec<Option<f64>> {
    r.get("data").and_then(Value::as_array).map(|a| a.iter().take(MAX_VALUES).map(|v| v.as_f64().filter(|x| *x >= 0.0 && x.is_finite())).collect()).unwrap_or_default()
}

/// Puts the answers together into the bars of `range`.
pub fn assemble(range: Range, today: Date, answers: &[(Request, Vec<Option<f64>>)]) -> Series {
    let mut values = std::collections::HashMap::new();
    for (req, data) in answers {
        for (i, v) in data.iter().enumerate() {
            values.insert(req.slot(i), *v);
        }
    }
    let get = |t: DateTime| values.get(&t).copied().flatten();
    let midnight = DateTime::at(today, 0);
    let bars = match range {
        Range::Today => (0..24).map(|h| midnight.plus_hours(h)).map(|t| Bar { start: t, wh: get(t) }).collect(),
        Range::Week => (0..7)
            .rev()
            .map(|back| {
                let day = DateTime::at(today.plus_days(-back), 0);
                let hours: Vec<Option<f64>> = (0..24).map(|h| get(day.plus_hours(h))).collect();
                Bar { start: day, wh: if hours.iter().all(Option::is_none) { None } else { Some(hours.iter().map(|x| x.unwrap_or(0.0)).sum()) } }
            })
            .collect(),
        Range::Month => (0..30).rev().map(|back| DateTime::at(today.plus_days(-back), 0)).map(|t| Bar { start: t, wh: get(t) }).collect(),
        Range::Year => (0..12).rev().map(|back| DateTime::at(today.first_of_month().plus_months(-back), 0)).map(|t| Bar { start: t, wh: get(t) }).collect(),
    };
    Series { range, bars }
}

fn align_right(values: &[Option<f64>], n: usize, at: impl Fn(usize) -> DateTime) -> Vec<Bar> {
    (0..n).map(|i| Bar { start: at(i), wh: (values.len() + i).checked_sub(n).and_then(|k| values.get(k).copied().flatten()) }).collect()
}

/// Older firmware: the history lists in get_energy_usage (past24h, past7d, past30d, past1y, oldest
/// first). None when this answer doesn't have the list for `range`.
pub fn from_usage(range: Range, usage: &Value, now: DateTime) -> Option<Series> {
    let o = usage.as_object()?;
    let list = |k: &str| -> Option<Vec<Option<f64>>> { o.get(k)?.as_array().map(|a| a.iter().take(MAX_VALUES).map(Value::as_f64).collect()) };
    let today = now.date;
    Some(match range {
        Range::Today => {
            let l = list("past24h")?;
            let hour_now = now;
            let by_hour: std::collections::HashMap<DateTime, Option<f64>> = l.iter().rev().enumerate().map(|(i, v)| (hour_now.plus_hours(-(i as i64)), *v)).collect();
            let bars = (0..24)
                .map(|h| DateTime::at(today, 0).plus_hours(h))
                .map(|t| Bar { start: t, wh: if t > hour_now { None } else { by_hour.get(&t).copied().flatten() } })
                .collect();
            Series { range, bars }
        }
        Range::Week => {
            let days = o.get("past7d")?.as_array()?;
            let sums: Vec<Option<f64>> = days
                .iter()
                .take(7)
                .map(|d| {
                    let hours: Option<Vec<Option<f64>>> = d.as_array().map(|a| a.iter().map(Value::as_f64).collect());
                    match hours {
                        Some(h) if !h.iter().all(Option::is_none) => Some(h.iter().map(|x| x.unwrap_or(0.0)).sum()),
                        _ => None,
                    }
                })
                .collect();
            Series { range, bars: align_right(&sums, 7, |i| DateTime::at(today.plus_days(-(6 - i as i64)), 0)) }
        }
        Range::Month => {
            let l = list("past30d")?;
            Series { range, bars: align_right(&l, 30, |i| DateTime::at(today.plus_days(-(29 - i as i64)), 0)) }
        }
        Range::Year => {
            let l = list("past1y")?;
            let m = today.first_of_month();
            Series { range, bars: align_right(&l, 12, |i| DateTime::at(m.plus_months(-(11 - i as i64)), 0)) }
        }
    })
}

/// Reads one graph, through the read-only view only.
pub fn read(c: &dyn Caller, range: Range, now: DateTime) -> TResult<Series> {
    let r = ReadOnly(c);
    let today = now.date;
    let mut answers = vec![];
    for req in requests(range, today) {
        match r.call(methods::GET_ENERGY_DATA, Some(req.params())) {
            Ok(v) => answers.push((req, parse_data(&v))),
            Err(e @ TapoError::DeviceError(..)) => {
                // No get_energy_data on this firmware: the lists in get_energy_usage, if it has them.
                return from_usage(range, &r.call(methods::GET_ENERGY_USAGE, None)?, now).ok_or(e);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(assemble(range, today, &answers))
}

/// "Export as CSV": the bars shown, one per line, with a dot as the decimal mark.
pub fn csv(series: &Series, price_per_kwh: Option<f64>, currency: &str) -> String {
    let mut out = String::from("start,energy_wh,energy_kwh");
    if price_per_kwh.is_some() {
        let c: String = currency.chars().filter(|c| c.is_alphanumeric()).collect();
        out.push_str(&format!(",cost_{}", if c.is_empty() { "cost".into() } else { c }));
    }
    out.push_str("\r\n");
    for b in &series.bars {
        let d = b.start.date;
        out.push_str(&format!("{:04}-{:02}-{:02} {:02}:00,", d.year, d.month, d.day, b.start.hour));
        match b.wh {
            Some(wh) => {
                out.push_str(&format!("{:.0},{:.3}", wh, wh / 1000.0));
                if let Some(p) = price_per_kwh {
                    out.push_str(&format!(",{:.2}", wh / 1000.0 * p));
                }
            }
            None => {
                out.push(',');
                if price_per_kwh.is_some() {
                    out.push(',');
                }
            }
        }
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> Date {
        Date::new(2026, 11, 13)
    }
    fn j(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn dates() {
        assert_eq!(Date::new(2026, 11, 13).seconds(), 1794528000);
        assert_eq!(Date::new(2026, 10, 1).seconds(), 1790812800);
        assert_eq!(Date::new(2026, 1, 1).seconds(), 1767225600);
        assert_eq!(Date::from_days(Date::new(2024, 2, 29).days()), Date::new(2024, 2, 29));
        assert_eq!(Date::new(2026, 3, 31).plus_months(-1), Date::new(2026, 2, 28));
        assert_eq!(Date::new(2026, 12, 14).weekday(), 1);
    }

    #[test]
    fn request_windows() {
        let t = requests(Range::Today, today());
        assert_eq!(t, vec![Request { start: today(), end: today(), interval: 60 }]);
        assert_eq!(t[0].params()["start_timestamp"], 1794528000);
        assert_eq!(requests(Range::Week, today())[0].start, Date::new(2026, 11, 7));
        assert_eq!(requests(Range::Month, today()), vec![Request { start: Date::new(2026, 10, 1), end: Date::new(2026, 10, 1), interval: 1440 }]);
        assert_eq!(requests(Range::Month, Date::new(2026, 10, 10)).iter().map(|r| r.start).collect::<Vec<_>>(), vec![Date::new(2026, 7, 1), Date::new(2026, 10, 1)]);
        assert_eq!(requests(Range::Year, today()).iter().map(|r| r.start).collect::<Vec<_>>(), vec![Date::new(2025, 1, 1), Date::new(2026, 1, 1)]);
        assert_eq!(requests(Range::Year, Date::new(2026, 12, 31)).iter().map(|r| r.start).collect::<Vec<_>>(), vec![Date::new(2026, 1, 1)]);
    }

    #[test]
    fn graphs() {
        let hourly = j(r#"{"local_time":"2026-11-13 14:25:31","data":[12,10,9,9,10,11,35,80,64,40,38,41,55,47,21,0,0,0,0,0,0,0,0,0]}"#);
        let req = requests(Range::Today, today())[0];
        let s = assemble(Range::Today, today(), &[(req, parse_data(&hourly))]);
        assert_eq!(s.bars.len(), 24);
        assert_eq!(s.peak().unwrap().wh, Some(80.0));
        assert_eq!(s.peak().unwrap().start.hour, 7);
        assert_eq!(s.total_wh(), 482.0);
        let req = requests(Range::Week, today())[0];
        let mut data = vec![Some(2.0); 6 * 24];
        data.extend(vec![Some(1.0); 10]);
        let s = assemble(Range::Week, today(), &[(req, data)]);
        assert_eq!((s.bars[0].wh, s.bars[6].wh), (Some(48.0), Some(10.0)));
        let daily = j(r#"{"data":[410,398,402,455,512,380,377,390,401,420,433,409,398,388,395,402,410,420,430,440,450,460,470,480,490,500,510,520,530,540,550,412,405,398,402,415,430,422,418,409,401,399,388,250]}"#);
        let s = assemble(Range::Month, today(), &[(requests(Range::Month, today())[0], parse_data(&daily))]);
        assert_eq!((s.bars[0].start.date, s.bars[0].wh, s.bars[29].wh), (Date::new(2026, 10, 15), Some(395.0), Some(250.0)));
        let reqs = requests(Range::Year, today());
        let last = j(r#"{"data":[14800,13700,14000,11900,11500,10200,9800,10000,11000,12600,14000,15500]}"#);
        let this = j(r#"{"data":[15200,13900,14100,12000,11800,10400,9900,10100,11200,12800,5300,0]}"#);
        let s = assemble(Range::Year, today(), &[(reqs[0], parse_data(&last)), (reqs[1], parse_data(&this))]);
        assert_eq!((s.bars[0].start.date, s.bars[0].wh), (Date::new(2025, 12, 1), Some(15500.0)));
        assert_eq!((s.bars[11].start.date, s.bars[11].wh), (Date::new(2026, 11, 1), Some(5300.0)));
        assert_eq!(parse_data(&j(r#"{"data":[1,"x",-5,4]}"#)), vec![Some(1.0), None, None, Some(4.0)]);
        let empty = assemble(Range::Today, today(), &[]);
        assert!(!empty.has_data() && empty.peak().is_none());
    }

    #[test]
    fn legacy_lists() {
        let u = j(r#"{"past24h":[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24],
            "past7d":[[1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1],[2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2,2],[0],[0],[0],[0],[10,10]],
            "past30d":[300,301,302,303,304,305,306,307,308,309,310,311,312,313,314,315,316,317,318,319,320,321,322,323,324,325,326,327,328,329],
            "past1y":[100,200,300,400,500,600,700,800,900,1000,1100,1200]}"#);
        let now = DateTime::at(today(), 14);
        let day = from_usage(Range::Today, &u, now).unwrap();
        assert_eq!((day.bars[14].wh, day.bars[0].wh, day.bars[15].wh), (Some(24.0), Some(10.0), None));
        let week = from_usage(Range::Week, &u, now).unwrap();
        assert_eq!(week.bars.iter().map(|b| b.wh).collect::<Vec<_>>(), vec![Some(24.0), Some(48.0), Some(0.0), Some(0.0), Some(0.0), Some(0.0), Some(20.0)]);
        let month = from_usage(Range::Month, &u, now).unwrap();
        assert_eq!((month.bars[0].wh, month.bars[29].wh), (Some(300.0), Some(329.0)));
        let year = from_usage(Range::Year, &u, now).unwrap();
        assert_eq!((year.bars[11].wh, year.bars[11].start.date), (Some(1200.0), Date::new(2026, 11, 1)));
        assert!(from_usage(Range::Year, &j(r#"{"today_energy":1}"#), now).is_none());
    }

    #[test]
    fn csv_export() {
        let s = Series { range: Range::Today, bars: vec![Bar { start: DateTime::at(today(), 0), wh: Some(1234.0) }, Bar { start: DateTime::at(today(), 1), wh: None }] };
        assert_eq!(csv(&s, Some(0.3), "€"), "start,energy_wh,energy_kwh,cost_cost\r\n2026-11-13 00:00,1234,1.234,0.37\r\n2026-11-13 01:00,,,\r\n");
        assert_eq!(csv(&s, None, "CHF").lines().next().unwrap(), "start,energy_wh,energy_kwh");
    }
}

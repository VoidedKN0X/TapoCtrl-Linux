// SPDX-License-Identifier: GPL-3.0-only
//! A hub temperature sensor's own record of the last 24 hours (Climate.kt): one value every quarter
//! of an hour, asked through the hub on the read-only path.

use serde_json::{Value, json};

use super::model;
use super::{Caller, ReadOnly, TResult, TapoError, methods};

pub const STEP: i64 = 900;
pub const MAX_POINTS: usize = 96;
/// What the sensor writes where it measured nothing.
const MISSING: i64 = -1000;

#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    /// Seconds since 1970 (the phone's clock).
    pub at: i64,
    pub temperature: f64,
    pub humidity: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct History {
    pub points: Vec<Point>,
    pub fahrenheit: bool,
}

impl History {
    /// The record ends now: the device's own clock can't say more than that (some firmware counts it
    /// in local time), so the quarters are laid out on the phone's clock.
    pub fn parse(reply: &Value, now: i64) -> TResult<History> {
        model::check_child_reply(reply)?;
        let r = reply.pointer("/responseData/result").filter(|v| v.is_object()).unwrap_or(reply);
        let ints = |key: &str| -> TResult<Vec<Option<i64>>> {
            let all = r.get(key).and_then(Value::as_array).ok_or(TapoError::DeviceError(-1, None))?;
            Ok(all[all.len().saturating_sub(MAX_POINTS)..].iter().map(Value::as_i64).collect())
        };
        let (temp, hum) = (ints("past24h_temp")?, ints("past24h_humidity")?);
        let n = temp.len().min(hum.len());
        let last = now / STEP * STEP;
        let points = (0..n)
            .filter_map(|k| {
                let (t, h) = (temp[temp.len() - n + k]?, hum[hum.len() - n + k]?);
                let ok = t != MISSING && (0..=100).contains(&h) && (-900..=1500).contains(&t);
                ok.then(|| Point { at: last - (n - 1 - k) as i64 * STEP, temperature: t as f64 / 10.0, humidity: h })
            })
            .collect();
        let fahrenheit = r.get("temp_unit").and_then(Value::as_str).is_some_and(|u| u.eq_ignore_ascii_case("fahrenheit"));
        Ok(History { points, fahrenheit })
    }
}

pub fn read(c: &dyn Caller, child_id: &str, now: i64) -> TResult<History> {
    let params = json!({"device_id": child_id, "requestData": {"method": methods::GET_TEMP_HUMIDITY_RECORDS}});
    History::parse(&ReadOnly(c).call(methods::CONTROL_CHILD, Some(params))?, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarters_end_now_and_gaps_are_left_out() {
        let r = json!({"responseData": {"error_code": 0, "result": {"past24h_temp": [200, -1000, 215], "past24h_humidity": [50, -1000, 52], "temp_unit": "celsius"}}});
        let h = History::parse(&r, 10_000).unwrap();
        assert!(!h.fahrenheit);
        assert_eq!(h.points, vec![Point { at: 9_900 - 1_800, temperature: 20.0, humidity: 50 }, Point { at: 9_900, temperature: 21.5, humidity: 52 }]);
        // No more than a day, lists of different lengths end together.
        let r = json!({"past24h_temp": vec![100; 200], "past24h_humidity": vec![40; 97], "temp_unit": "fahrenheit"});
        let h = History::parse(&r, 10_000).unwrap();
        assert!(h.fahrenheit && h.points.len() == MAX_POINTS);
        assert!(History::parse(&json!({"responseData": {"error_code": -1}}), 0).is_err());
        assert!(History::parse(&json!({}), 0).is_err());
    }
}

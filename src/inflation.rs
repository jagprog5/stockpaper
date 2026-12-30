//! US consumer prices (CPI-U, seasonally adjusted), monthly, from the Bureau
//! of Labor Statistics. Its keyless access allows few requests a day, so the
//! answer is kept for most of one.

use crate::quotes::{Failure, Quote};
use chrono::{Datelike, Months, NaiveDate};
use serde_json::Value;
use std::{fs, time::Duration};

pub struct Inflation {
    /// The middle of each month and its price level, oldest first.
    months: Vec<(NaiveDate, f64)>,
}

/// What was kept if it can't be had; with none, the wallpaper does without.
pub fn fetch() -> (Option<Inflation>, Option<Failure>) {
    let kept = crate::cache_dir().join("inflation.json");
    let age = fs::metadata(&kept).ok().and_then(|m| m.modified().ok()?.elapsed().ok());
    let old = || parse(&fs::read_to_string(&kept).ok()?);
    if age.is_some_and(|a| a < Duration::from_secs(20 * 3600)) {
        if let Some(i) = old() {
            return (Some(i), None);
        }
    }
    match ask() {
        Ok((text, new)) => {
            let _ = fs::write(&kept, text);
            (Some(new), None)
        }
        Err(e) => (old(), Some(e)),
    }
}

fn ask() -> Result<(String, Inflation), Failure> {
    let failure = |short: &str, detail: String| Failure { short: short.into(), detail: format!("inflation: {detail}") };
    let year = chrono::Utc::now().year();
    let ask = format!(r#"{{"seriesid":["CUSR0000SA0"],"startyear":"{}","endyear":"{year}"}}"#, year - 6);
    let mut answer = crate::quotes::agent()
        .post("https://api.bls.gov/publicAPI/v1/timeseries/data/")
        .header("Content-Type", "application/json")
        .send(ask)
        .map_err(|e| failure("Can't reach BLS for inflation", e.to_string()))?;
    let status = answer.status();
    if !status.is_success() {
        return Err(failure(&format!("{} from BLS for inflation", status.as_u16()), status.to_string()));
    }
    let text = answer.body_mut().read_to_string().unwrap_or_default();
    match parse(&text) {
        Some(new) => Ok((text, new)),
        None => Err(failure("No inflation data from BLS", text.chars().take(300).collect())),
    }
}

fn parse(body: &str) -> Option<Inflation> {
    let json: Value = serde_json::from_str(body).ok()?;
    // a month may have no figure ("-"), as October 2025 has none
    let mut months: Vec<_> = json["Results"]["series"][0]["data"]
        .as_array()?
        .iter()
        .filter_map(|m| {
            let month = m["period"].as_str()?.strip_prefix('M')?.parse().ok()?;
            let date = NaiveDate::from_ymd_opt(m["year"].as_str()?.parse().ok()?, month, 15)?;
            Some((date, m["value"].as_str()?.parse().ok()?))
        })
        .collect();
    months.sort_by_key(|m| m.0);
    (!months.is_empty()).then_some(Inflation { months })
}

impl Inflation {
    /// The price level on a day. After the latest month it is an estimate:
    /// going on at the pace of the year before.
    pub fn at(&self, day: NaiveDate) -> f64 {
        let i = self.months.partition_point(|m| m.0 <= day);
        if i == 0 {
            return self.months[0].1;
        }
        let a = self.months[i - 1];
        let Some(b) = self.months.get(i) else {
            let before = a.0 - Months::new(12);
            let pace = if self.months[0].0 <= before { a.1 / self.at(before) } else { 1.0 };
            return a.1 * pace.powf((day - a.0).num_days() as f64 / 365.0);
        };
        a.1 + (b.1 - a.1) * (day - a.0).num_days() as f64 / (b.0 - a.0).num_days() as f64
    }

    /// Prices in the buying power of the quote's last day; the last day's
    /// change stays as quoted.
    pub fn real(&self, q: &Quote) -> Quote {
        let today = q.dates[q.dates.len() - 1];
        let since = |day| self.at(today) / self.at(day);
        let ago = |change: Option<f64>, months| change.map(|c| (1.0 + c) / since(today - Months::new(months)) - 1.0);
        let first = since(q.dates[0]);
        let line = q.line.iter().zip(&q.dates).map(|(v, d)| (1.0 + v) * since(*d) / first - 1.0).collect();
        Quote { day: q.day, year: ago(q.year, 12), four: ago(q.four, 48), line, dates: q.dates.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        let m = |y, p, v| format!(r#"{{"year":"{y}","period":"M{p}","value":"{v}"}}"#);
        let data = [m(2026, "11", "110"), m(2025, "12", "102"), m(2025, "10", "-"), m(2025, "11", "100")].join(",");
        let i = parse(&format!(r#"{{"Results":{{"series":[{{"data":[{data}]}}]}}}}"#)).unwrap();
        let day = |m, d| NaiveDate::from_ymd_opt(2025, m, d).unwrap();
        assert_eq!((i.at(day(11, 15)), i.at(day(11, 30)), i.at(day(1, 1))), (100.0, 101.0, 100.0));
        assert!(parse(r#"{"Results":{}}"#).is_none());
    }

    #[test]
    fn buying_power() {
        let day = |y, m| NaiveDate::from_ymd_opt(y, m, 15).unwrap();
        let i = Inflation { months: vec![(day(2024, 1), 100.0), (day(2025, 1), 110.0)] };
        // a year past the last figure, at the same pace
        assert!((i.at(day(2026, 1)) - 121.0).abs() < 0.1);
        let dates = vec![day(2024, 1), day(2025, 1)];
        let r = i.real(&Quote { day: 0.01, year: Some(0.21), four: None, line: vec![0.0, 0.21], dates });
        assert!((r.year.unwrap() - 0.1).abs() < 1e-9 && (r.line[1] - 0.1).abs() < 1e-9);
        assert_eq!((r.day, r.four, r.line[0]), (0.01, None, 0.0));
    }
}

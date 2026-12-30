//! The config file: tickers and their portions, never money.

use chrono::NaiveTime;
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    portfolio: toml::Table,
    #[serde(default)]
    update: Update,
    #[serde(default)]
    chart: Chart,
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields, default)]
pub struct Chart {
    /// How many years the chart shows, up to now.
    pub years: u32,
    /// Lines colored by how their holdings were doing, bars by the last day.
    pub colors: bool,
    /// Over how many months before each point.
    pub color_months: u32,
}

impl Default for Chart {
    fn default() -> Self {
        Chart { years: 4, colors: false, color_months: 3 }
    }
}

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields, default)]
struct Update {
    every_days: u32,
    at: String,
    refetch_days: u32,
}

impl Default for Update {
    fn default() -> Self {
        Update { every_days: 3, at: "07:00".into(), refetch_days: 14 }
    }
}

/// When to update, besides at logon.
#[derive(Debug, PartialEq)]
pub struct Schedule {
    pub every_days: u32,
    pub at: NaiveTime,
}

impl std::fmt::Display for Schedule {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let days = if self.every_days == 1 { "day".into() } else { format!("{} days", self.every_days) };
        write!(f, "every {days} at {}", self.at.format("%H:%M"))
    }
}

#[derive(Debug)]
pub struct Config {
    /// Ticker and share of the whole (the shares add up to 1), largest first.
    pub holdings: Vec<(String, f64)>,
    /// How many days an update fetches again before the last one kept.
    pub refetch_days: u32,
    pub schedule: Schedule,
    pub chart: Chart,
}

const NO_MONEY: &str = "use a portion such as 62.5, not a money amount";

pub fn read(file: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    parse(&text).map_err(|e| format!("{}: {e}", file.display()))
}

pub fn parse(text: &str) -> Result<Config, String> {
    let raw: Raw = toml::from_str(text).map_err(|e| format!("{e}\n(portions are plain numbers: {NO_MONEY})"))?;
    let mut holdings = Vec::new();
    for (ticker, value) in raw.portfolio {
        let portion = match value {
            toml::Value::Integer(i) => i as f64,
            toml::Value::Float(f) => f,
            other => return Err(format!("{ticker} = {other}: {NO_MONEY}")),
        };
        if !portion.is_finite() || portion <= 0.0 {
            return Err(format!("{ticker} = {portion}: a portion must be more than 0"));
        }
        if portion > 100.0 {
            return Err(format!("{ticker} = {portion} is over 100: {NO_MONEY}"));
        }
        let ok = |c: char| c.is_ascii_alphanumeric() || ".-^=".contains(c);
        if ticker.is_empty() || !ticker.chars().all(ok) {
            return Err(format!("\"{ticker}\" doesn't look like a ticker"));
        }
        let ticker = ticker.to_uppercase();
        if holdings.iter().any(|(t, _)| *t == ticker) {
            return Err(format!("{ticker} is listed twice"));
        }
        holdings.push((ticker, portion));
    }
    if holdings.is_empty() {
        return Err("[portfolio] is empty".into());
    }
    let every_days = raw.update.every_days;
    // the longest Task Scheduler takes
    if !(1..=31).contains(&every_days) {
        return Err("every_days must be from 1 to 31".into());
    }
    let at = NaiveTime::parse_from_str(&raw.update.at, "%H:%M").map_err(|_| "at must be a time such as \"07:00\" or \"18:30\"")?;
    let refetch_days = raw.update.refetch_days;
    if !(7..=365).contains(&refetch_days) {
        return Err("refetch_days must be from 7 to 365".into());
    }
    if !(1..=5).contains(&raw.chart.years) {
        return Err("years must be from 1 to 5".into());
    }
    if !(1..=24).contains(&raw.chart.color_months) {
        return Err("color_months must be from 1 to 24".into());
    }
    let total: f64 = holdings.iter().map(|h| h.1).sum();
    holdings.iter_mut().for_each(|h| h.1 /= total);
    holdings.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(Config { holdings, refetch_days, schedule: Schedule { every_days, at }, chart: raw.chart })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_and_sorts() {
        let c = parse("[portfolio]\nb = 1\nA = 2\n\"BRK-B\" = 1.0").unwrap();
        let expect = [("A", 0.5), ("B", 0.25), ("BRK-B", 0.25)];
        assert_eq!(c.holdings, expect.map(|(t, p)| (t.to_string(), p)));
    }

    #[test]
    fn refuses_money_and_nonsense() {
        for bad in ["A = 12345.67", "A = \"$50\"", "A = $50", "A = 1,000", "A = 0", "A = -5", "A = nan", "", "a = 1\nA = 1", "\"A/../B\" = 1"] {
            assert!(parse(&format!("[portfolio]\n{bad}")).is_err(), "{bad} was accepted");
        }
    }

    #[test]
    fn refetch_days() {
        let days = |s: &str| parse(&format!("[portfolio]\nA = 1\n{s}")).map(|c| c.refetch_days);
        assert_eq!(days(""), Ok(14));
        assert_eq!(days("[update]\nrefetch_days = 30"), Ok(30));
        assert!(days("[update]\nrefetch_days = 1").is_err());
    }

    #[test]
    fn schedule() {
        let when = |s: &str| parse(&format!("[portfolio]\nA = 1\n[update]\n{s}")).map(|c| c.schedule.to_string());
        assert_eq!(when("").unwrap(), "every 3 days at 07:00");
        assert_eq!(when("every_days = 1\nat = \"18:30\"").unwrap(), "every day at 18:30");
        for bad in ["every_days = 0", "every_days = 32", "at = \"25:00\"", "at = \"7 AM\"", "at = 7"] {
            assert!(when(bad).is_err(), "{bad} was accepted");
        }
    }

    #[test]
    fn years() {
        let years = |s: &str| parse(&format!("[portfolio]\nA = 1\n{s}")).map(|c| c.chart.years);
        assert_eq!(years(""), Ok(4));
        assert_eq!(years("[chart]\nyears = 5"), Ok(5));
        assert!(years("[chart]\nyears = 6").is_err() && years("[chart]\nyears = 0").is_err());
    }

    #[test]
    fn example_is_valid() {
        parse(include_str!("../config.example.toml")).unwrap();
    }
}

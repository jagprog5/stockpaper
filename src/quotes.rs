//! Prices, from Yahoo Finance's unofficial chart feed (no key). Only tickers
//! are ever sent. To change source, replace `ask` and `parse`.
//!
//! What was fetched is kept, so an update asks only for the last days, and
//! for nothing while the market stays shut.

use chrono::{DateTime, Datelike, Months, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, thread::sleep, time::Duration};

#[derive(Clone, Debug)]
pub struct Quote {
    /// Price change since the previous trading day's close, as a fraction.
    pub day: f64,
    /// Change over a year with dividends reinvested, as a fraction; none for
    /// funds younger than that.
    pub year: Option<f64>,
    /// The same over 4 years.
    pub four: Option<f64>,
    /// The past 5 years (or what there is of them), a value per trading day,
    /// the last one now: the change since the first.
    pub line: Vec<f64>,
    /// The days of the line.
    pub dates: Vec<NaiveDate>,
}

pub fn agent() -> ureq::Agent {
    let settings = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false);
    #[cfg(windows)]
    let settings = {
        use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
        settings.tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
    };
    settings.build().into()
}

const DAY: i64 = 86400;

/// A trading day: its number, its close, and the close adjusted for
/// dividends and splits since.
type Day = (i32, f64, f64);

#[derive(Serialize, Deserialize, Clone, Debug)]
struct History {
    price: f64,
    /// The day the price is from.
    today: i32,
    /// Nothing new comes before this time (Unix seconds).
    shut_until: i64,
    /// When all of it was last fetched.
    whole: i64,
    days: Vec<Day>,
}

/// Why an update failed: a few words for the wallpaper, and all of it for the
/// log.
pub struct Failure {
    pub short: String,
    pub detail: String,
}

/// The tickers' quotes, `None` for one that doesn't exist. If anything fails,
/// all are as last kept: the chart needs them to end on the same day.
pub fn fetch(tickers: &[&str], refetch_days: u32) -> (Vec<Option<Quote>>, Option<Failure>) {
    let file = |ticker: &str| crate::cache_dir().join(format!("{ticker}.json"));
    let read = |t: &&str| serde_json::from_str(&fs::read_to_string(file(t)).ok()?).ok();
    let kept: Vec<Option<History>> = tickers.iter().map(read).collect();
    let updated = tickers.iter().zip(&kept).map(|(ticker, kept)| {
        let history = update(ticker, kept.as_ref(), refetch_days)?;
        let quote = history.as_ref().map(|h| h.quote().map_err(|e| unreadable(ticker, e))).transpose()?;
        Ok((history, quote))
    });
    match updated.collect::<Result<Vec<_>, Failure>>() {
        Ok(all) => {
            for (ticker, (history, _)) in tickers.iter().zip(&all) {
                // Only a saving: without it the next update fetches more.
                let _ = history.as_ref().and_then(|h| serde_json::to_string(h).ok()).map(|t| fs::write(file(ticker), t));
            }
            (all.into_iter().map(|(_, quote)| quote).collect(), None)
        }
        Err(e) => (kept.iter().map(|h| h.as_ref()?.quote().ok()).collect(), Some(e)),
    }
}

fn unreadable(ticker: &str, detail: String) -> Failure {
    Failure { short: format!("Unreadable {ticker} data from Yahoo Finance"), detail: format!("{ticker}: {detail}") }
}

/// What was kept with what is new since.
fn update(ticker: &str, kept: Option<&History>, refetch_days: u32) -> Result<Option<History>, Failure> {
    let now = chrono::Utc::now().timestamp();
    if let Some(h) = kept.filter(|h| now < h.shut_until) {
        return Ok(Some(h.clone()));
    }
    // Now and then all of it anew, for corrections to old prices.
    if let Some(h) = kept.filter(|h| now - h.whole < 30 * DAY) {
        let last = NaiveDate::from_num_days_from_ce_opt(h.today).and_then(|d| d.and_hms_opt(0, 0, 0));
        let from = last.map_or(0, |d| d.and_utc().timestamp()) - refetch_days as i64 * DAY;
        let Some(new) = ask(ticker, from, now)? else { return Ok(None) };
        if let Some(joined) = join(h, new) {
            return Ok(Some(joined));
        }
    }
    Ok(ask(ticker, now - (5 * 366 + 20) * DAY, now)?.map(|h| History { whole: now, ..h }))
}

fn ask(ticker: &str, from: i64, to: i64) -> Result<Option<History>, Failure> {
    // another address, to try out failures
    let feed = std::env::var("STOCKPAPER_FEED").unwrap_or("https://query1.finance.yahoo.com".into());
    let url = format!(
        "{feed}/v8/finance/chart/{}?period1={from}&period2={to}&interval=1d",
        ticker.replace('^', "%5E").replace('=', "%3D"),
    );
    let agent = agent();
    let mut failure = None;
    // The network may still be coming up just after logon or waking.
    for wait in [0, 5, 15, 40] {
        sleep(Duration::from_secs(wait));
        let (short, detail) = match agent.get(&url).header("User-Agent", "Mozilla/5.0").call() {
            Ok(r) if r.status() == 404 => return Ok(None),
            Ok(mut r) if r.status().is_success() => {
                let body = r.body_mut().read_to_string().map_err(|e| unreadable(ticker, e.to_string()))?;
                return parse(&body).map(Some).map_err(|e| unreadable(ticker, e));
            }
            Ok(r) => (format!("{} from Yahoo Finance", r.status().as_u16()), r.status().to_string()),
            Err(e) => ("Can't reach Yahoo Finance".to_string(), e.to_string()),
        };
        failure = Some(Failure { short, detail: format!("{ticker}: {detail}") });
    }
    Err(failure.expect("asked at least once"))
}

fn parse(body: &str) -> Result<History, String> {
    let json: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let r = &json["chart"]["result"][0];
    let number = |key: &str| r["meta"][key].as_f64().ok_or(format!("no {key} in the price feed's answer"));
    let price = number("regularMarketPrice")?;
    let time = number("regularMarketTime")? as i64;
    let offset = r["meta"]["gmtoffset"].as_i64().unwrap_or(0);
    let date = |t: i64| Some(DateTime::from_timestamp(t + offset, 0)?.date_naive());

    let array = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let closes = array(&r["indicators"]["quote"][0]["close"]);
    let adjusted = array(&r["indicators"]["adjclose"][0]["adjclose"]);
    // days without a price are dropped
    let days = array(&r["timestamp"])
        .iter()
        .zip(closes.iter().zip(&adjusted))
        .filter_map(|(t, (c, a))| Some((date(t.as_i64()?)?.num_days_from_ce(), c.as_f64()?, a.as_f64()?)))
        .collect();

    // With the closing price in, nothing changes until the next weekday's
    // opening (an hour early, for when the clocks change).
    let session = &r["meta"]["currentTradingPeriod"]["regular"];
    let shut_until = match (session["start"].as_i64(), session["end"].as_i64()) {
        // overnight the session given is already the next one
        (Some(start), _) if time < start => start,
        (Some(start), Some(end)) if time >= end => {
            let mut next = start + DAY;
            while date(next).is_some_and(|d| d.weekday().number_from_monday() > 5) {
                next += DAY;
            }
            next - 3600
        }
        _ => 0,
    };
    Ok(History { price, today: date(time).ok_or("bad time")?.num_days_from_ce(), shut_until, whole: 0, days })
}

/// The kept days, then the new ones; `None` if they don't meet. A dividend or
/// split since changes all earlier prices by one factor, seen where they meet.
fn join(old: &History, new: History) -> Option<History> {
    // the old last day may have been under way
    let sure = &old.days[..old.days.len().checked_sub(1)?];
    let (was, is) = new.days.iter().find_map(|n| Some((sure.iter().find(|o| o.0 == n.0)?, n)))?;
    let (close, adjusted) = (is.1 / was.1, is.2 / was.2);
    let oldest = new.today - 5 * 366 - 20;
    let mut days: Vec<Day> =
        sure.iter().filter(|d| d.0 < is.0 && d.0 >= oldest).map(|d| (d.0, d.1 * close, d.2 * adjusted)).collect();
    days.extend(new.days.iter().filter(|d| d.0 >= is.0));
    Some(History { whole: old.whole, days, ..new })
}

impl History {
    fn quote(&self) -> Result<Quote, String> {
        let day = |n: i32| NaiveDate::from_num_days_from_ce_opt(n).unwrap_or_default();
        let (days, price, today) = (&self.days, self.price, day(self.today));
        let before = days.iter().rfind(|d| d.0 < self.today).ok_or("no earlier close")?;
        let since = |months: u32| days.iter().rposition(|d| day(d.0) <= today - Months::new(months));
        let change = |i: usize| price / days[i].2 - 1.0;

        let past: Vec<_> = days[since(60).unwrap_or(0)..].iter().filter(|d| d.0 < self.today).collect();
        let dates = past.iter().map(|d| day(d.0)).chain([today]).collect();
        let mut line: Vec<f64> = past.iter().map(|d| d.2 / past[0].2 - 1.0).collect();
        line.push(price / past[0].2 - 1.0);
        Ok(Quote { day: price / before.1 - 1.0, year: since(12).map(change), four: since(48).map(change), line, dates })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(first: &str) -> String {
        let t = |s: &str| format!("{s}T15:00:00Z").parse::<DateTime<chrono::Utc>>().unwrap().timestamp();
        format!(
            r#"{{"chart":{{"result":[{{"meta":{{"regularMarketPrice":110,"regularMarketTime":{},"gmtoffset":-18000}},
            "timestamp":[{},{},{},{}],"indicators":{{"quote":[{{"close":[90,95,100,109]}}],"adjclose":[{{"adjclose":[80,null,100,109]}}]}}}}]}}}}"#,
            t("2026-12-29"), t(first), t("2026-06-01"), t("2026-12-28"), t("2026-12-29"),
        )
    }

    #[test]
    fn changes() {
        let q = parse(&feed("2025-12-29"))
            .and_then(|h| h.quote())
            .unwrap();
        assert!((q.day - 0.10).abs() < 1e-9, "against yesterday's close, not today's");
        assert!((q.year.unwrap() - 0.375).abs() < 1e-9, "with dividends");
        assert_eq!(q.four, None);
        assert_eq!(q.line.len(), 3);
    }

    #[test]
    fn young_fund_has_no_year() {
        assert_eq!(parse(&feed("2026-02-02")).unwrap().quote().unwrap().year, None);
    }

    #[test]
    fn four_years() {
        let q = parse(&feed("2022-12-29"))
            .and_then(|h| h.quote())
            .unwrap();
        assert!((q.four.unwrap() - 0.375).abs() < 1e-9);
        assert_eq!(q.line[0], 0.0);
    }

    fn history(days: Vec<Day>) -> History {
        let last = *days.last().unwrap();
        History { price: last.1, today: last.0, shut_until: 0, whole: 7, days }
    }

    #[test]
    fn joins_after_a_split_and_dividend() {
        let n = 740_000;
        let old = history(vec![(n, 100.0, 80.0), (n + 1, 110.0, 88.0), (n + 2, 120.0, 96.0), (n + 3, 999.0, 999.0)]);
        // since then: 2 for 1, and a dividend taking 10% off earlier adjusted prices
        let new = history(vec![(n + 1, 55.0, 39.6), (n + 2, 60.0, 43.2), (n + 3, 61.0, 61.0), (n + 4, 62.0, 62.0)]);
        let j = join(&old, new).unwrap();
        assert_eq!(j.days.iter().map(|d| d.0 - n).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
        assert!((j.days[0].1 - 50.0).abs() < 1e-9 && (j.days[0].2 - 36.0).abs() < 1e-9);
        assert_eq!((j.days[3].1, j.price, j.whole), (61.0, 62.0, 7), "the unfinished day replaced");
        // too long ago to meet
        assert!(join(&old, history(vec![(n + 50, 1.0, 1.0), (n + 51, 1.0, 1.0)])).is_none());
    }

    #[test]
    fn shut_until_the_next_weekday() {
        // Friday 2026-12-18, 9:30 to 16:00 in New York
        let at = |s: &str| s.parse::<DateTime<chrono::Utc>>().unwrap().timestamp();
        let (start, end) = (at("2026-12-18T14:30:00Z"), at("2026-12-18T21:00:00Z"));
        let shut = |time: i64| {
            let meta = format!(r#""regularMarketPrice":1,"regularMarketTime":{time},"gmtoffset":-18000,"currentTradingPeriod":{{"regular":{{"start":{start},"end":{end}}}}}"#);
            parse(&format!(r#"{{"chart":{{"result":[{{"meta":{{{meta}}}}}]}}}}"#)).unwrap().shut_until
        };
        assert_eq!(shut(end), at("2026-12-21T13:30:00Z"));
        assert_eq!(shut(end - 1), 0);
        assert_eq!(shut(start - 17 * 3600), start);
    }
}

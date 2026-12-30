#![cfg_attr(windows, windows_subsystem = "windows")]

mod config;
mod inflation;
mod quotes;
mod render;
#[cfg(windows)]
mod windows;

use render::{Holding, Screen};
use std::{
    fs,
    path::{Path, PathBuf},
};

const HELP: &str = "stockpaper: your portfolio as the desktop background

  stockpaper install             set it up: at logon and every few days
  stockpaper update              redraw the wallpaper now
  stockpaper uninstall           stop, and put the old wallpaper back
  stockpaper draw <config> <png> [width height]
                                 only draw an image

Settings, log and image: %LOCALAPPDATA%\\Stockpaper";

/// Where fetched prices are kept between updates.
fn cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    let dir = base.join("Stockpaper").join("cache");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Fetches prices and draws; the image is replaced only once it's complete.
/// If fetching fails it's drawn from what was kept, saying so, and why is
/// returned.
fn draw(config: &Path, image: &Path, screen: &Screen) -> Result<Option<String>, String> {
    let config = config::read(config)?;
    let tickers: Vec<&str> = config.holdings.iter().map(|(ticker, _)| ticker.as_str()).collect();
    let (quotes, no_prices) = quotes::fetch(&tickers, config.refetch_days);
    let last = quotes.iter().flatten().filter_map(|q| q.dates.last()).max().copied();
    let Some(last) = last else {
        return Err(no_prices.map_or("no prices found for any ticker".into(), |f| f.detail));
    };
    let (inflation, no_inflation) = inflation::fetch();
    let notice = match (&no_prices, &no_inflation) {
        (Some(f), _) => Some(format!("{}. Prices from {}", f.short, last.format("%b %-d"))),
        (None, Some(f)) => Some(f.short.clone()),
        (None, None) => None,
    };
    // left out if there are no new prices: the notice says what they are from
    let updated = no_prices.is_none().then(|| chrono::Local::now().format("Updated %b %-d, %-I:%M %p").to_string());
    let holdings: Vec<Holding> =
        config.holdings.into_iter().zip(quotes).map(|((ticker, share), quote)| Holding { ticker, share, quote }).collect();
    let map = render::draw(screen, &holdings, inflation.as_ref(), &config.chart, updated.as_deref(), notice.as_deref(), &render::Fonts::load()?)?;
    let part = image.with_extension("part");
    fs::write(&part, map.encode_png().map_err(|e| e.to_string())?)
        .and_then(|_| fs::rename(&part, image))
        .map_err(|e| format!("{}: {e}", image.display()))?;
    Ok(no_prices.or(no_inflation).map(|f| f.detail))
}

/// What was done, and what it had to do without.
fn told(done: String, failed: Option<String>) -> String {
    failed.map_or(done.clone(), |f| format!("{done} from kept data, as fetching FAILED: {f}"))
}

fn draw_only(args: &[String]) -> Result<String, String> {
    let number = |i: usize, or: u32| args.get(i).map_or(Ok(or), |a| a.parse().map_err(|_| format!("{a} isn't a size")));
    let (width, height) = (number(2, 1920)?, number(3, 1080)?);
    if !(320..=16384).contains(&width) || !(200..=16384).contains(&height) {
        return Err("sizes from 320x200 to 16384x16384".into());
    }
    let work = render::Area { x: 0.0, y: 0.0, w: width as f32, h: height as f32 };
    let failed = draw(Path::new(&args[0]), Path::new(&args[1]), &Screen { width, height, work, scale: 1.0 })?;
    Ok(told(format!("drew {}", args[1]), failed))
}

#[cfg(windows)]
fn on_windows(command: &str) -> Result<String, String> {
    let home = windows::home()?;
    fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    let config = home.join("config.toml");
    let update = || {
        let image = windows::new_image(&home);
        let failed = draw(&config, &image, &windows::screen())?;
        windows::set_wallpaper(&image, &home).map(|_| told("wallpaper updated".into(), failed))
    };
    let done = match command {
        "update" => update().and_then(|done| {
            // the settings may have changed since it was scheduled
            let schedule = config::read(&config)?.schedule;
            Ok(if windows::reschedule(&home, &schedule)? { format!("{done}; from now on {schedule}") } else { done })
        }),
        "install" => (|| {
            if !config.exists() {
                // a config.toml beside the program is taken as yours
                let beside = std::env::current_exe().ok().and_then(|e| fs::read_to_string(e.with_file_name("config.toml")).ok());
                let text = beside.unwrap_or_else(|| include_str!("../config.example.toml").into());
                fs::write(&config, text).map_err(|e| e.to_string())?;
            }
            update()?;
            let schedule = config::read(&config)?.schedule;
            windows::install(&home, &schedule)?;
            Ok(format!("installed: updates at logon and {schedule}.\nYour portfolio: {}", config.display()))
        })(),
        _ => windows::uninstall(&home).map(|_| format!("uninstalled. Your settings are still in {}", home.display())),
    };
    // The scheduled runs have nowhere to print, so the last run's result is kept.
    let line = match &done {
        Ok(m) => format!("ok: {m}"),
        Err(e) => format!("FAILED: {e}"),
    };
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let _ = fs::write(home.join("last-run.txt"), format!("{now} {command} {line}\r\n"));
    done
}

#[cfg(not(windows))]
fn on_windows(_: &str) -> Result<String, String> {
    Err("only `draw` works outside Windows for now".into())
}

fn main() {
    #[cfg(windows)]
    windows::attach_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(c @ ("install" | "update" | "uninstall")) if args.len() == 1 => on_windows(c),
        Some("draw") if (3..=5).contains(&args.len()) => draw_only(&args[1..]),
        _ => Ok(HELP.into()),
    };
    match result {
        Ok(m) => println!("{m}"),
        Err(e) => {
            eprintln!("stockpaper: {e}");
            std::process::exit(1);
        }
    }
}

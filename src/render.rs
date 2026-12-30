//! Draws the wallpaper: how far the whole was below its peak, then a graph of
//! the whole and one of each holding, all on one scale; beside them the
//! changes, and bars of the portions.

use crate::{config::Chart, inflation::Inflation, quotes::Quote};
use chrono::{Datelike, Months, NaiveDate};
use tiny_skia::*;

#[derive(Clone, Copy)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub struct Screen {
    pub width: u32,
    pub height: u32,
    /// The part the taskbar doesn't cover.
    pub work: Area,
    /// 1.0 at 96 DPI.
    pub scale: f32,
}

pub struct Holding {
    pub ticker: String,
    pub share: f64,
    pub quote: Option<Quote>,
}

pub type Rgb = [f32; 3];

const PAGE: Rgb = [17.0; 3];
/// Between a line and its start.
const SHADE: Rgb = [24.0; 3];
/// A line that neither rose nor fell.
const FLAT: Rgb = [120.0; 3];
/// The portions' slices: a flat day, and a good and a bad one.
const SLICE_GRAY: Rgb = [72.0; 3];
const SLICE_UP: Rgb = [30.0, 150.0, 70.0];
const SLICE_DOWN: Rgb = [190.0, 52.0, 54.0];
/// The change over a day that gives a slice its full color.
const DAY_FULL: f64 = 0.02;
const INK: Rgb = [245.0, 245.0, 245.0];
const INK_SOFT: Rgb = [165.0, 165.0, 165.0];
const UP: Rgb = [70.0, 205.0, 110.0];
const DOWN: Rgb = [255.0, 105.0, 105.0];

/// The change over 3 months that gives a line its full color; over other
/// times it grows with the square root, as prices spread.
const TREND_FULL: f64 = 0.12;

/// Trading days in 5 years.
const SPAN: usize = 1256;
/// The curves are averaged over slices this wide, in pixels at 96 DPI.
const SLICE: f32 = 4.0;

fn paint(c: Rgb, alpha: f32) -> Paint<'static> {
    let mut p = Paint { anti_alias: true, ..Default::default() };
    p.set_color(Color::from_rgba(c[0] / 255.0, c[1] / 255.0, c[2] / 255.0, alpha).unwrap());
    p
}

pub fn percent(change: Option<f64>) -> String {
    let Some(c) = change else { return "n/a".into() };
    let c = (c * 10000.0).round() / 100.0;
    let sign = if c > 0.0 { "+" } else if c < 0.0 { "\u{2212}" } else { "" };
    format!("{sign}{:.2}%", c.abs())
}

/// A change over 4 years as the steady yearly one that adds up to it.
fn per_year(four: Option<f64>) -> String {
    let yearly = percent(four.map(|c| (1.0 + c).powf(0.25) - 1.0));
    if four.is_some() { yearly + "/yr" } else { yearly }
}

fn ink(change: Option<f64>) -> Rgb {
    match change {
        Some(c) if c >= 0.00005 => UP,
        Some(c) if c <= -0.00005 => DOWN,
        _ => INK_SOFT,
    }
}

struct Font<'a>(ttf_parser::Face<'a>);

struct Glyph<'p> {
    to: &'p mut PathBuilder,
    x: f32,
    y: f32,
    k: f32,
}

impl ttf_parser::OutlineBuilder for Glyph<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.to.move_to(self.x + x * self.k, self.y - y * self.k);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.to.line_to(self.x + x * self.k, self.y - y * self.k);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        let (sx, sy, k) = (self.x, self.y, self.k);
        self.to.quad_to(sx + a * k, sy - b * k, sx + x * k, sy - y * k);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        let (sx, sy, k) = (self.x, self.y, self.k);
        self.to.cubic_to(sx + a * k, sy - b * k, sx + c * k, sy - d * k, sx + x * k, sy - y * k);
    }
    fn close(&mut self) {
        self.to.close();
    }
}

impl Font<'_> {
    fn width(&self, text: &str, size: f32) -> f32 {
        let k = size / self.0.units_per_em() as f32;
        text.chars().map(|c| self.0.glyph_hor_advance(self.0.glyph_index(c).unwrap_or_default()).unwrap_or(0) as f32 * k).sum()
    }

    /// Draws with `y` as the baseline; returns where the text ends.
    fn draw(&self, map: &mut Pixmap, text: &str, size: f32, x: f32, y: f32, color: Rgb) -> f32 {
        let k = size / self.0.units_per_em() as f32;
        let mut path = PathBuilder::new();
        let mut at = x;
        for c in text.chars() {
            let id = self.0.glyph_index(c).unwrap_or_default();
            self.0.outline_glyph(id, &mut Glyph { to: &mut path, x: at, y, k });
            at += self.0.glyph_hor_advance(id).unwrap_or(0) as f32 * k;
        }
        if let Some(path) = path.finish() {
            map.fill_path(&path, &paint(color, 1.0), FillRule::Winding, Transform::identity(), None);
        }
        at
    }
}

pub struct Fonts {
    regular: Vec<u8>,
    bold: Vec<u8>,
}

impl Fonts {
    pub fn load() -> Result<Fonts, String> {
        let dir = match std::env::var("WINDIR") {
            Ok(w) => format!("{w}\\Fonts\\"),
            Err(_) => "/mnt/c/Windows/Fonts/".into(), // drawing from WSL
        };
        let read = |name: &str| std::fs::read(format!("{dir}{name}")).map_err(|e| format!("font {name}: {e}"));
        Ok(Fonts { regular: read("segoeui.ttf")?, bold: read("segoeuib.ttf")? })
    }
}

/// Values by trading day, all as parts of the portfolio now (1), the last one
/// now; 0 before a holding's first day.
struct Stack {
    dates: Vec<NaiveDate>,
    /// The whole's growth, from 1; a holding that joins doesn't count as any.
    growth: Vec<f64>,
    /// One a holding with prices, as they come.
    bands: Vec<Vec<f64>>,
}

/// Today's portions taken as held all along. A holding younger than the chart
/// joins on its first day.
fn stack(holdings: &[Holding], start: Option<NaiveDate>) -> Stack {
    let quoted = || holdings.iter().filter_map(|h| Some((h.share, h.quote.as_ref()?)));
    let dates: &[NaiveDate] = quoted().map(|(_, q)| &q.dates[..]).max_by_key(|d| d.len()).unwrap_or(&[]);
    let all = dates.len();
    let cut = start.map_or(0, |s| dates.partition_point(|d| *d < s).saturating_sub(1));
    let (dates, days) = (&dates[cut..], all - cut);
    let mut bands = Vec::new();
    for (share, q) in quoted() {
        let now = 1.0 + q.line[q.line.len() - 1];
        let mut values = vec![0.0; all - q.line.len()];
        values.extend(q.line.iter().map(|v| share * (1.0 + v) / now));
        bands.push(values.split_off(cut));
    }
    let mut growth = vec![1.0; days];
    for d in 1..days {
        let held = || bands.iter().filter(|b: &&Vec<f64>| b[d - 1] > 0.0);
        let (was, is) = (held().map(|b| b[d - 1]).sum::<f64>(), held().map(|b| b[d]).sum::<f64>());
        growth[d] = growth[d - 1] * if was > 0.0 { is / was } else { 1.0 };
    }
    Stack { dates: dates.to_vec(), growth, bands }
}

/// How a holding was doing on each day, -1 (down) to 1 (up): its change over
/// the months before, or over what there is of them.
fn trend(line: &[f64], months: u32) -> Vec<f64> {
    let full = TREND_FULL * (months as f64 / 3.0).sqrt();
    let of = |i: usize| {
        let back = i.min(months as usize * 21);
        if back == 0 {
            return 0.0;
        }
        let change = (1.0 + line[i]) / (1.0 + line[i - back]) - 1.0;
        // a shorter time is not blown up: its first days say little
        (change.abs() / full).min(1.0).powf(0.7).copysign(change)
    };
    (0..line.len()).map(of).collect()
}

/// A line's gray turned to green and red along the chart.
fn gradient(line: &[f64], months: u32, days: usize, span: usize, from: f32, to: f32) -> Option<Paint<'static>> {
    // only from what the chart shows, or its start is colored by a time before it
    let shown = trend(&line[line.len().saturating_sub(days)..], months);
    let stops = smooth(&shown, span, ((to - from) / 10.0) as usize)
        .into_iter()
        .map(|(at, v)| {
            let full = if v >= 0.0 { UP } else { DOWN };
            let [r, g, b] = std::array::from_fn(|i| (FLAT[i] + (full[i] - FLAT[i]) * v.abs() as f32) / 255.0);
            Some(GradientStop::new(at as f32, Color::from_rgba(r, g, b, 1.0)?))
        })
        .collect::<Option<Vec<_>>>()?;
    let ends = (Point::from_xy(from, 0.0), Point::from_xy(to, 0.0));
    let shader = LinearGradient::new(ends.0, ends.1, stops, SpreadMode::Pad, Transform::identity())?;
    Some(Paint { shader, anti_alias: true, ..Default::default() })
}

/// The change of the whole: what the holdings are worth now over what the same
/// shares were worth then.
fn total(parts: impl Iterator<Item = (f64, Option<f64>)>) -> Option<f64> {
    let (mut now, mut then) = (0.0, 0.0);
    for (share, change) in parts {
        now += share;
        then += share / (1.0 + change?);
    }
    (then > 0.0).then(|| now / then - 1.0)
}

/// How far each value is below the highest until then, as a fraction.
fn drops(growth: &[f64]) -> Vec<f64> {
    let mut peak = f64::MIN;
    growth
        .iter()
        .map(|g| {
            peak = peak.max(*g);
            g / peak - 1.0
        })
        .collect()
}

/// Points across the chart (0 to 1) and values there: averages over equal
/// widths, between the exact first and last ones.
fn smooth(values: &[f64], span: usize, slices: usize) -> Vec<(f64, f64)> {
    let last = values.len() - 1;
    let at = |i: f64| 1.0 - (last as f64 - i) / span as f64;
    let mut out = vec![(at(0.0), values[0])];
    let each = (span as f64 / slices as f64).max(1.0);
    let mut from = 0.0;
    while from + each <= last as f64 {
        let (a, b) = (from as usize, ((from + each) as usize).max(from as usize + 1));
        out.push((at((a + b - 1) as f64 / 2.0), values[a..b].iter().sum::<f64>() / (b - a) as f64));
        from += each;
    }
    out.push((1.0, values[last]));
    out
}

/// Gray turned to green or red by the change of a day.
fn slice_color(day: f64) -> Rgb {
    let full = if day >= 0.0 { SLICE_UP } else { SLICE_DOWN };
    let much = (day.abs() / DAY_FULL).min(1.0).powf(0.7) as f32;
    std::array::from_fn(|i| SLICE_GRAY[i] + (full[i] - SLICE_GRAY[i]) * much)
}

pub fn draw(screen: &Screen, holdings: &[Holding], inflation: Option<&Inflation>, chart: &Chart, updated: Option<&str>, notice: Option<&str>, fonts: &Fonts) -> Result<Pixmap, String> {
    let face = |data| ttf_parser::Face::parse(data, 0).map(Font).map_err(|e| format!("font: {e}"));
    let (regular, bold) = (face(&fonts.regular)?, face(&fonts.bold)?);
    let s = screen.scale;
    let mut map = Pixmap::new(screen.width, screen.height).ok_or("bad screen size")?;
    let [r, g, b] = PAGE.map(|c| c as u8);
    map.fill(Color::from_rgba8(r, g, b, 255));
    let same = Transform::identity();

    // All in today's buying power, so that inflation is a flat line.
    let real = |h: &Holding| {
        let quote = h.quote.as_ref().map(|q| inflation.map_or_else(|| q.clone(), |i| i.real(q)));
        Holding { ticker: h.ticker.clone(), share: h.share, quote }
    };
    let holdings: &[Holding] = &holdings.iter().map(real).collect::<Vec<_>>();

    // The table's columns, to the right of the chart.
    let (size, small) = (15.0 * s, 12.0 * s);
    let changes = |day, year, four| [(per_year(four), ink(four)), (percent(year), ink(year)), (percent(day), ink(day))];
    let figures = |h: &Holding| match &h.quote {
        Some(q) => changes(Some(q.day), q.year, q.four),
        None => [("no price".to_string(), INK_SOFT), (String::new(), INK), (String::new(), INK)],
    };
    let whole = |of: fn(&Quote) -> Option<f64>| total(holdings.iter().filter_map(|h| Some((h.share, of(h.quote.as_ref()?)))));
    let day_of_whole = whole(|q| Some(q.day));
    let totals = changes(day_of_whole, whole(|q| q.year), whole(|q| q.four));
    let heads = ["4 years", "1 year", "1 day"];
    let gap = 20.0 * s;
    let names = holdings.iter().map(|h| bold.width(&h.ticker, size)).fold(bold.width("TOTAL", size), f32::max);
    let columns: Vec<f32> = (0..3)
        .map(|c| holdings.iter().map(|h| bold.width(&figures(h)[c].0, size)).fold(regular.width(heads[c], size).max(bold.width(&totals[c].0, size)), f32::max))
        .collect();
    let title = updated.map_or("Backdated portfolio".to_string(), |u| format!("Backdated portfolio. {u}"));
    // the title goes above the columns, none of the graphs' height taken for it
    let names = names.max(regular.width(&title, small) - columns.iter().map(|c| c + gap).sum::<f32>());
    let table = names + columns.iter().map(|c| c + gap).sum::<f32>() + 1.6 * gap;
    // to its right the bars: each row's portion, and the whole
    let (thick, lead, apart) = (54.0 * s, 84.0 * s, 10.0 * s);
    let side = table + lead + 2.0 * thick + apart + 0.8 * gap;

    let w = screen.work;
    let plot = Area { x: w.x, y: w.y + 10.0 * s, w: (w.w - side).max(w.w * 0.4), h: w.h - 34.0 * s };
    let (right, bottom) = (plot.x + plot.w, plot.y + plot.h);

    let quotes = holdings.iter().filter_map(|h| h.quote.as_ref());
    let today = quotes.filter_map(|q| q.dates.last().copied()).max().ok_or("no dates")?;
    // the left edge moves along with the days
    let from = today - Months::new(12 * chart.years);
    let stack = stack(holdings, Some(from));
    let days = stack.bands.first().map_or(0, |b| b.len());
    if days < 2 {
        return Err("too few prices to draw".into());
    }
    // with only younger holdings, the chart begins empty
    let covered = holdings.iter().any(|h| h.quote.as_ref().is_some_and(|q| q.dates[0] <= from));
    let span = if covered { days - 1 } else { (SPAN * chart.years as usize / 5).max(days - 1) };
    let slices = (plot.w / (SLICE * s)) as usize;

    // The whole on top, then each holding: its growth from 1 at its start.
    struct Panel<'a> {
        holding: Option<&'a Holding>,
        growth: Vec<f64>,
        low: f64,
        high: f64,
        y: f32,
        h: f32,
    }
    let of = |h: &Holding| {
        let line = h.quote.as_ref().map_or(&[][..], |q| &q.line[q.line.len().saturating_sub(days)..]);
        line.iter().map(|v| (1.0 + v) / (1.0 + line[0])).collect()
    };
    let each = holdings.iter().map(|h| (Some(h), of(h)));
    let mut panels: Vec<Panel> = std::iter::once((None, stack.growth.clone()))
        .chain(each)
        .map(|(holding, growth)| {
            let (low, high) = growth.iter().fold((1.0, 1.0), |(l, h): (f64, f64), v| (l.min(*v), h.max(*v)));
            Panel { holding, growth, low, high, y: 0.0, h: 0.0 }
        })
        .collect();
    // All on one scale, so each is as high as it moved; but none under a row's height.
    let pad = 9.0 * s;
    let strip = Area { h: 64.0 * s, ..plot };
    let room = plot.h - 2.0 * pad * (panels.len() + 1) as f32 - strip.h;
    let least = (20.0 * s).min(room / panels.len() as f32);
    let ranges: Vec<f64> = panels.iter().map(|p| p.high - p.low).collect();
    let heights = |unit: f32| ranges.iter().map(|r| (*r as f32 * unit).max(least)).collect::<Vec<_>>();
    let (mut unit, mut above) = (0.0, room * 1000.0);
    for _ in 0..60 {
        let middle = (unit + above) / 2.0;
        if heights(middle).iter().sum::<f32>() <= room { unit = middle } else { above = middle }
    }
    // on top, how far the whole was below its peak
    let mut free = plot.y + strip.h + 2.0 * pad;
    for (p, h) in panels.iter_mut().zip(heights(unit)) {
        (p.y, p.h) = (free + pad, h);
        free += h + 2.0 * pad;
    }
    let y = |p: &Panel, v: f64| p.y + p.h / 2.0 - (v - (p.low + p.high) / 2.0) as f32 * unit;
    let curve = |p: &Panel| -> Vec<(f32, f32)> {
        smooth(&p.growth, span, slices).into_iter().map(|(at, v)| (plot.x + plot.w * at as f32, y(p, v))).collect()
    };
    // where a row's figures go; the whole's graph and its drops are one
    let middle = |p: &Panel| if p.holding.is_none() { ((strip.y + p.y + p.h) / 2.0).max(w.y + 72.0 * s) } else { p.y + p.h / 2.0 };
    let line = |width: f32| Stroke { width: width * s, line_join: LineJoin::Round, ..Default::default() };

    for (n, p) in panels.iter().enumerate() {
        if n > 0 && let Some(divider) = tiny_skia::Rect::from_xywh(w.x, p.y - pad, plot.w + table, s) {
            map.fill_rect(divider, &paint(INK, if n == 1 { 0.22 } else { 0.08 }), same, None);
        }
        if p.growth.len() < 2 {
            continue;
        }
        let (points, level) = (curve(p), y(p, 1.0));
        let mut path = PathBuilder::new();
        path.move_to(points[0].0, points[0].1);
        points[1..].iter().for_each(|(x, y)| path.line_to(*x, *y));
        let mut fill = path.clone();
        fill.line_to(right, level);
        fill.line_to(points[0].0, level);
        fill.close();
        if let Some(fill) = fill.finish() {
            map.fill_path(&fill, &paint(SHADE, 1.0), FillRule::Winding, same, None);
        }
        // where it began, and with inflation still is
        if let Some(rule) = tiny_skia::Rect::from_xywh(points[0].0, level, right - points[0].0, s) {
            map.fill_rect(rule, &paint(INK, 0.22), same, None);
        }
        let changes: Vec<f64> = p.growth.iter().map(|g| g - 1.0).collect();
        let colored = chart.colors.then(|| gradient(&changes, chart.color_months, days, span, plot.x, right)).flatten();
        if let Some(path) = path.finish() {
            map.stroke_path(&path, &colored.unwrap_or_else(|| paint(FLAT, 1.0)), &line(2.0), same, None);
        }
    }

    // The strip of drops, from its top down to the worst.
    let drops = drops(&stack.growth);
    let deepest = (0..days).min_by(|a, b| drops[*a].total_cmp(&drops[*b])).unwrap_or(0);
    let scale = drops[deepest].min(-0.01);
    let depths: Vec<(f32, f32)> = smooth(&drops, span, slices)
        .into_iter()
        .map(|(at, v)| (plot.x + plot.w * at as f32, strip.y + strip.h * (v / scale) as f32))
        .collect();
    let mut edge = PathBuilder::new();
    edge.move_to(depths[0].0, strip.y);
    for (x, y) in &depths {
        edge.line_to(*x, *y);
    }
    if let Some(edge) = edge.finish() {
        map.stroke_path(&edge, &paint(INK_SOFT, 0.7), &line(1.0), same, None);
    }
    if let Some(level) = tiny_skia::Rect::from_xywh(plot.x, strip.y, plot.w, s) {
        map.fill_rect(level, &paint(INK, 0.3), same, None);
    }

    // Each month a faint line through all graphs, to see what goes together.
    for month in 1..=12 * chart.years {
        let day = today.with_day(1).unwrap_or(today) - Months::new(month - 1);
        let x = plot.x + plot.w * (day - from).num_days() as f32 / (today - from).num_days() as f32;
        let rule = tiny_skia::Rect::from_xywh(x, plot.y, s, bottom - plot.y);
        if let Some(rule) = rule.filter(|_| day.month() > 1 && day > from) {
            map.fill_rect(rule, &paint(INK, 0.035), same, None);
        }
    }

    // The calendar years.
    for year in from.year()..=today.year() {
        let day = NaiveDate::from_ymd_opt(year, 1, 1).unwrap_or(today);
        if day < from {
            continue;
        }
        let x = plot.x + plot.w * (day - from).num_days() as f32 / (today - from).num_days() as f32;
        if let Some(rule) = tiny_skia::Rect::from_xywh(x, plot.y, s, bottom - plot.y) {
            map.fill_rect(rule, &paint(INK, 0.1), same, None);
        }
        // a year just begun is labeled on, past the chart's edge
        regular.draw(&mut map, &year.to_string(), small, x + 5.0 * s, bottom + 17.0 * s, INK_SOFT);
    }

    let name = if inflation.is_some() { "Inflation scaled flat" } else { "Value at the start" };
    // on the whole's level or under it: the last spot clear of the line
    let (level, wide, points) = (y(&panels[0], 1.0), bold.width(name, small), curve(&panels[0]));
    let clear = |x: f32, base: f32| {
        let beside = points.iter().filter(|p| p.0 > x - 6.0 * s && p.0 < x + wide + 6.0 * s);
        let inside = base - small > panels[0].y - pad && base < panels[0].y + panels[0].h + pad;
        inside && beside.into_iter().all(|p| p.1 < base - small - 4.0 * s || p.1 > base + 5.0 * s)
    };
    let end = right - wide - 10.0 * s;
    let steps = (0..).map(|n| end - n as f32 * 8.0 * s).take_while(|x| *x > plot.x);
    let mut spots = steps.flat_map(|x| [(x, level - 6.0 * s), (x, level + 16.0 * s)]);
    if let Some((left, base)) = spots.find(|(x, base)| clear(*x, *base)) {
        regular.draw(&mut map, name, small, left, base, INK_SOFT);
    }

    // The table, each row beside its graph.
    let text = right + 1.6 * gap;
    let mut edges = vec![text + names];
    for c in &columns {
        edges.push(edges[edges.len() - 1] + gap + c);
    }
    for (c, head) in heads.iter().enumerate() {
        regular.draw(&mut map, head, small, edges[c + 1] - regular.width(head, small), w.y + 52.0 * s, INK_SOFT);
    }
    for p in &panels {
        let base = middle(p) + size * 0.35;
        bold.draw(&mut map, p.holding.map_or("TOTAL", |h| &h.ticker), size, text, base, INK);
        for (c, (figure, ink)) in p.holding.map_or(totals.clone(), figures).iter().enumerate() {
            bold.draw(&mut map, figure, size, edges[c + 1] - bold.width(figure, size), base, *ink);
        }
    }

    // The portions stacked up beside the rows, a line from each row to its
    // own; to their right the whole, with a line from the total.
    let (near, far) = (edges[3] + 10.0 * s, edges[3] + lead);
    let (top, whole) = (plot.y + 12.0 * s, plot.h - 12.0 * s);
    let mut bar = |x: f32, from: f32, to: f32, day: Option<f64>, share: f64| {
        let color = slice_color(day.filter(|_| chart.colors).unwrap_or(0.0));
        if let Some(slice) = tiny_skia::Rect::from_ltrb(x, from + 0.75 * s, x + thick, (to - 0.75 * s).max(from + 1.5 * s)) {
            map.fill_rect(slice, &paint(color, 1.0), same, None);
        }
        if to - from >= small * 1.1 {
            let portion = if share < 1.0 { format!("{:.1}%", share * 100.0) } else { "100%".into() };
            let left = x + (thick - bold.width(&portion, small)) / 2.0;
            bold.draw(&mut map, &portion, small, left, (from + to) / 2.0 + small * 0.36, INK);
        }
    };
    let mut leads = PathBuilder::new();
    let mut from = top;
    for (p, h) in panels[1..].iter().zip(holdings) {
        let to = from + whole * h.share as f32;
        bar(far, from, to, h.quote.as_ref().map(|q| q.day), h.share);
        let (row, slice, half) = (middle(p), (from + to) / 2.0, (near + far) / 2.0);
        leads.move_to(near, row);
        leads.cubic_to(half, row, half, slice, far - 4.0 * s, slice);
        from = to;
    }
    let last = far + thick + apart;
    bar(last, top, bottom, day_of_whole, 1.0);
    // over the top of the portions
    let (row, over, center, bend) = (middle(&panels[0]), plot.y, last + thick / 2.0, 8.0 * s);
    leads.move_to(near, row);
    leads.cubic_to((near + far) / 2.0, row, (near + far) / 2.0, over, far, over);
    leads.line_to(center - bend, over);
    leads.quad_to(center, over, center, over + bend);
    leads.line_to(center, top - 2.0 * s);
    if let Some(leads) = leads.finish() {
        map.stroke_path(&leads, &paint(INK_SOFT, 0.55), &line(1.0), same, None);
    }

    // The strip's figures: the worst beside its low, the current at the end.
    // Text goes along the bottom, moved until clear of the drops.
    let base = strip.y + strip.h - 3.0 * s;
    let clear = |x: f32, wide: f32| {
        let over = depths.iter().filter(|d| d.0 > x - 6.0 * s && d.0 < x + wide + 6.0 * s);
        x >= plot.x && x + wide <= right && over.into_iter().all(|d| d.1 < base - small)
    };
    let name = "Below its peak";
    let first = plot.x + 28.0 * s + regular.width(name, small);
    let place = |x: f32, wide: f32, end: f32| {
        let steps = (0..400).map(|n| n as f32 * 2.0 * s);
        steps.flat_map(|d| [x + d, x - wide - d]).find(|x| *x >= first && *x + wide <= end && clear(*x, wide))
    };
    let now = percent(Some(drops[days - 1]));
    let wide = bold.width(&now, small) + regular.width(" now", small);
    let end = right - 10.0 * s;
    let left = place(end, wide, end).unwrap_or(end - wide);
    let after = bold.draw(&mut map, &now, small, left, base, ink(Some(drops[days - 1])));
    regular.draw(&mut map, " now", small, after, base, INK_SOFT);
    let figure = percent(Some(drops[deepest]));
    let when = stack.dates[deepest].format(" worst, %b %Y").to_string();
    let wide = bold.width(&figure, small) + regular.width(&when, small);
    let low = plot.x + plot.w * (1.0 - (days - 1 - deepest) as f32 / span as f32);
    if let Some(x) = place(low, wide, left - 16.0 * s) {
        let end = bold.draw(&mut map, &figure, small, x, base, ink(Some(drops[deepest])));
        regular.draw(&mut map, &when, small, end, base, INK_SOFT);
    }
    if clear(plot.x + 12.0 * s, regular.width(name, small)) {
        regular.draw(&mut map, name, small, plot.x + 12.0 * s, base, INK_SOFT);
    }

    if inflation.is_some() {
        let note = "after inflation";
        // over both columns it goes for, with a line to each side
        let (from, to, wide) = (edges[1] - columns[0], edges[2], regular.width(note, small));
        let left = (from + to - wide) / 2.0;
        regular.draw(&mut map, note, small, left, w.y + 36.0 * s, INK_SOFT);
        for (a, b) in [(from, left - 6.0 * s), (left + wide + 6.0 * s, to)] {
            if let Some(side) = tiny_skia::Rect::from_ltrb(a, w.y + 32.0 * s, b, w.y + 33.0 * s) {
                map.fill_rect(side, &paint(INK_SOFT, 0.5), same, None);
            }
        }
    }
    regular.draw(&mut map, &title, small, edges[3] - regular.width(&title, small), w.y + 16.0 * s, INK_SOFT);
    // under the total's figures, a line for each sentence
    for (n, sentence) in notice.iter().flat_map(|n| n.split(". ")).enumerate() {
        let left = edges[3] - bold.width(sentence, small);
        bold.draw(&mut map, sentence, small, left, middle(&panels[0]) + (24.0 + 16.0 * n as f32) * s, DOWN);
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(line: Vec<f64>) -> Quote {
        let day = |i| NaiveDate::from_ymd_opt(2026, 1, 1).unwrap() + chrono::Days::new(i as u64);
        let dates = (0..line.len()).map(day).collect();
        Quote { day: 0.0, year: None, four: None, line, dates }
    }

    #[test]
    fn stacking() {
        // half in what doubled, half in what joined on the third day
        let hold = |t: &str, line| Holding { ticker: t.into(), share: 0.5, quote: Some(quote(line)) };
        let holdings = [hold("NEW", vec![0.0, 0.0]), hold("OLD", vec![0.0, 0.5, 0.5, 1.0])];
        let young = stack(&holdings, None);
        assert_eq!(young.growth, [1.0, 1.5, 1.5, 1.5 * 1.0 / 0.875], "joining is no growth");
        assert_eq!(young.bands[0], [0.0, 0.0, 0.5, 0.5]);
        assert_eq!(young.bands[1], [0.25, 0.375, 0.375, 0.5]);
    }

    #[test]
    fn a_later_start() {
        let hold = Holding { ticker: "A".into(), share: 1.0, quote: Some(quote(vec![0.0, 1.0, 1.0, 3.0])) };
        let s = stack(&[hold], NaiveDate::from_ymd_opt(2026, 1, 3));
        assert_eq!(s.bands[0], [0.5, 0.5, 1.0]);
    }

    #[test]
    fn trends() {
        let mut line = vec![0.0; 100];
        line[99] = TREND_FULL;
        let t = trend(&line, 3);
        assert!((t[98], t[0]) == (0.0, 0.0) && (t[99] - 1.0).abs() < 1e-9);
        line[99] = -0.5;
        assert_eq!(trend(&line, 3)[99], -1.0);
    }

    #[test]
    fn totals() {
        // 50 that was 25, and 50 that was 50: 100 from 75
        let t = total([(0.5, Some(1.0)), (0.5, Some(0.0))].into_iter()).unwrap();
        assert!((t - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(total([(0.5, Some(1.0)), (0.5, None)].into_iter()), None);
    }

    #[test]
    fn drops_from_peaks() {
        let d = drops(&[1.0, 2.0, 1.0, 1.5, 4.0]);
        assert_eq!(d, [0.0, 0.0, -0.5, -0.25, 0.0]);
    }

    #[test]
    fn smoothing() {
        let jagged: Vec<f64> = (0..1200).map(|i| (i % 2) as f64).collect();
        let points = smooth(&jagged, 1199, 100);
        assert_eq!((points[0], points[points.len() - 1]), ((0.0, 0.0), (1.0, 1.0)));
        assert!(points[1..points.len() - 1].iter().all(|p| (p.1 - 0.5).abs() < 0.1));
        assert!(points.windows(2).all(|w| w[0].0 < w[1].0));
        // half as old as the chart: from its middle
        assert_eq!(smooth(&jagged[..600], 1198, 100)[0].0, 0.5);
    }

    #[test]
    fn slice_colors() {
        assert_eq!((slice_color(0.0), slice_color(0.03), slice_color(-0.02)), (SLICE_GRAY, SLICE_UP, SLICE_DOWN));
    }

    #[test]
    fn percents() {
        assert_eq!(percent(Some(0.0123)), "+1.23%");
        assert_eq!(percent(Some(-0.004)), "\u{2212}0.40%");
        assert_eq!(percent(Some(-0.00001)), "0.00%");
        assert_eq!(percent(None), "n/a");
        assert_eq!(per_year(Some(1.1f64.powi(4) - 1.0)), "+10.00%/yr");
        assert_eq!(per_year(None), "n/a");
    }
}

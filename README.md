# Stockpaper

Your portfolio as the Windows desktop background, redrawn at logon and every 3 days at 7 AM (or
when the PC is next on); `every_days` and `at` change that from the next update.

![Graphs of a portfolio and its three funds, with bars of their portions](example.png)

*An example portfolio (60% VTI, 30% VXUS, 10% BND), not anyone's real one.*

- A graph of the whole, then one of each holding, over the past 4 years, moving
  along with the days. Today's portions are taken as shares held all along.
- All graphs have one scale: a taller one moved more. `years` shows 1 to 5
  years; a holding younger than the chart starts on its first day.
- All is in today's buying power, by US consumer prices (CPI, from the Bureau
  of Labor Statistics; after the latest month, going on at the past year's
  pace). Only the 1 day change is as quoted.
- Level line in each graph: where it started. Above it the money buys more than
  it did.
- On the right the portions stacked up, a line from each holding to its own, and
  beside them the whole.
- `colors = true` colors each line by the change over the `color_months` before
  each point (3 unless set), full at 12% for 3 months; and the bars by the last
  day's change, full at 2%.
- On top, on a scale of its own: how far the whole was below its highest until
  then.
- The faint vertical lines are months.
- The top right says when prices were last updated; if they weren't, why is in
  red under the total.
- Green or red text: up or down. All else is gray.
- 1 day is against the previous trading day's close; 1 and 4 years include dividends.
- The 4 years figure is per year: the steady yearly change that adds up to it.

    stockpaper install      set it up (a config.toml beside the program is used)
    stockpaper update       redraw now
    stockpaper uninstall    stop, and put the old wallpaper back
    stockpaper draw <config> <png> [width height]

Settings are in `%LOCALAPPDATA%\Stockpaper\config.toml` (see
`config.example.toml`): tickers and portions, never money. `last-run.txt`
beside it says how the last run went; if
fetching fails, the chart is drawn from the prices kept, with why in red.

Fetched prices are kept in `cache` beside the settings: an update asks only for
the last days, and for nothing while the market is shut. Deleting it is safe.

Prices are from Yahoo Finance's unofficial feed, without a key; only tickers
are sent. Runs as you, through Task Scheduler; nothing stays running.

Build: `cargo build --release --target x86_64-pc-windows-gnu`

## License

Under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

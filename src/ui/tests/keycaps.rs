//! Keys on plates: in the footer, and beside the choices in the panel
//! titles they cycle. Every test renders, then clicks what the frame
//! recorded, the way the mouse would.

use super::*;
use crate::app::{InsiderChartWindow, NewsLayout, NewsScope};
use crate::keymap::Action;
use crate::ui::hits::Button;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

fn draw(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| ui::draw(f, app)).unwrap();
    let buf = terminal.backend().buffer().clone();
    buf.content()
        .chunks(usize::from(width))
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn button(app: &App, want: Button) -> Rect {
    app.hits
        .buttons
        .iter()
        .rev()
        .find(|(_, b)| *b == want)
        .map(|(r, _)| *r)
        .unwrap_or_else(|| panic!("no {want:?} in {:?}", app.hits.buttons))
}

fn press(app: &mut App, want: Button) {
    let r = button(app, want);
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: r.x + r.width / 2,
        row: r.y,
        modifiers: KeyModifiers::NONE,
    };
    assert!(app.handle_mouse(click), "{want:?} did nothing");
}

/// A capital key is the letter with shift; a plate saying "A" would read
/// as the plain key, since keycaps print capitals.
#[test]
fn a_capital_key_names_its_shift() {
    assert_eq!(ui::keycap::label("A"), "⇧A");
    assert_eq!(ui::keycap::label("x"), "x");
    assert_eq!(ui::keycap::label("pgup/pgdn"), "pgup/pgdn");
    assert_eq!(ui::keycap::label("+-"), "+-");
}

/// The footer draws each key on its plate, and a click on a hint presses
/// its key; quit is never a click away.
#[test]
fn footer_hints_are_keycaps_a_click_presses() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
    terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
    let buf = terminal.backend().buffer().clone();
    let theme = app.theme;
    let footer_y = 39;
    let plate = &buf[(1, footer_y)];
    assert_eq!(plate.symbol(), "q");
    assert!(
        plate.modifier.contains(Modifier::REVERSED | Modifier::BOLD),
        "{plate:?}"
    );
    assert_eq!(
        buf[(5, footer_y)].fg,
        theme.subtle().fg.unwrap_or(Color::Reset)
    );
    assert!(
        !app.hits
            .buttons
            .iter()
            .any(|(_, b)| *b == Button::Key(Action::Quit)),
        "quit is clickable"
    );
    press(&mut app, Button::Key(Action::Card));
    assert!(app.article_overlay.open, "v card did not open the card");
}

/// A key the frame already drew in a title is not named again in the
/// footer; a key no title shows stays there.
#[test]
fn the_footer_leaves_out_keys_a_title_shows() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let screen = draw(&mut app, 160, 40);
    let footer = screen.lines().last().unwrap();
    // The chart's toolbar and its preset pills carry these keys.
    assert!(!footer.contains("c/m/i/b/e/n"), "{footer}");
    assert!(!footer.contains("preset"), "{footer}");
    assert!(footer.contains("q  quit"), "{footer}");
    assert!(footer.contains("↑↓  select"), "{footer}");
    // Help stays, though the header names it too: it is the way in.
    assert!(footer.contains("?  help"), "{footer}");
}

#[test]
fn summary_keeps_a_clickable_brief_toggle_in_the_footer() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Summary);
    let toggle = Button::Key(Action::Brief);
    for (width, height) in [(180, 42), (110, 32), (80, 24), (24, 16)] {
        let screen = draw(&mut app, width, height);
        let footer = screen.lines().last().unwrap();
        assert!(footer.contains("⇧B  brief"), "{width}x{height}: {footer}");
        if width >= 80 {
            assert!(
                app.hits
                    .buttons
                    .iter()
                    .any(|(r, b)| *b == toggle && r.y < height - 1)
            );
            assert!(!footer.contains("x  layout"), "{footer}");
        }
        assert_eq!(button(&app, toggle).y, height - 1);
        press(&mut app, toggle);
        assert!(app.in_brief());

        let screen = draw(&mut app, width, height);
        let footer = screen.lines().last().unwrap();
        assert!(
            footer.contains("⇧B  hide brief"),
            "{width}x{height}: {footer}"
        );
        assert_eq!(button(&app, toggle).y, height - 1);
        press(&mut app, toggle);
        assert!(!app.in_brief());
    }
}

#[test]
fn brief_header_closes_with_a_click_even_without_the_footer() {
    for bare in [false, true] {
        let mut app = fake_app();
        app.view_idx = ui::view_index(ui::ViewId::Summary);
        app.positions.push(Position {
            symbol: "AAPL".into(),
            qty: 10.,
            avg_price: 101.,
        });
        app.frozen_now = chrono::DateTime::from_timestamp(1_700_010_000, 0);
        super::press(&mut app, KeyCode::Char('B'));
        if bare {
            super::press(&mut app, KeyCode::Char('z'));
        }
        assert_eq!(app.bare, bare);
        let expected = if bare { 1 } else { 2 };
        let loading = draw(&mut app, 110, 32);
        assert_eq!(loading.matches("⇧B  hide brief").count(), expected);
        app.brief.data = Some(Box::default());
        for width in [180, 110] {
            let frame = draw(&mut app, width, 32);
            assert_eq!(frame.matches("⇧B  hide brief").count(), expected);
            assert!(frame.contains("Portfolio today +145.00 USD"), "{frame}");
        }
        let (r, _) = app
            .hits
            .buttons
            .iter()
            .find(|(r, b)| *b == Button::Key(Action::Brief) && r.y < 31)
            .copied()
            .unwrap();
        assert!(app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: r.x,
            row: r.y,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(!app.in_brief());
    }
}

/// The chart's title lists the presets behind their key and the session
/// switch behind its own; the bottom border carries the chart's switches,
/// each lit while on. A click works like the key.
#[test]
fn the_chart_title_and_toolbar_take_clicks() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    let screen = draw(&mut app, 160, 40);
    let title = screen.lines().find(|l| l.contains("╭ AAPL")).unwrap();
    assert!(title.contains(" t   1d/5m  5d 1mo 6mo 1y "), "{title}");
    assert!(title.contains("⇧E  ext "), "{title}");
    let bottom = screen
        .lines()
        .find(|l| l.contains("candles"))
        .unwrap_or_else(|| panic!("{screen}"));
    for want in [
        " c  candles",
        " m  MA",
        " e  SMA",
        " i  RSI",
        " b  vol",
        " n  news",
    ] {
        assert!(bottom.contains(want), "{want:?} missing: {bottom}");
    }

    press(&mut app, Button::Preset(2));
    assert_eq!((app.range, app.interval), app.chart.presets[2]);
    draw(&mut app, 160, 40);
    let before = app.sessions;
    press(&mut app, Button::Key(Action::ToggleExtended));
    assert_ne!(app.sessions, before);
    draw(&mut app, 160, 40);
    let rsi = app.show_rsi;
    press(&mut app, Button::Key(Action::ToggleRsi));
    assert_ne!(app.show_rsi, rsi);
    draw(&mut app, 160, 40);
    press(&mut app, Button::Key(Action::ChartStyle));
    assert_eq!(app.chart_style, crate::app::ChartStyle::Line);
}

/// Where the chart's keys do not act (the News view's chart), no toolbar.
#[test]
fn the_news_chart_has_no_toolbar() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    draw(&mut app, 160, 40);
    assert!(
        !app.hits
            .buttons
            .iter()
            .any(|(_, b)| *b == Button::Key(Action::ToggleRsi)),
        "{:?}",
        app.hits.buttons
    );
    // The preset still works there, as its key does.
    press(&mut app, Button::Preset(1));
    assert_eq!((app.range, app.interval), app.chart.presets[1]);
}

/// The News title shows the four scopes and the three layouts as pills
/// behind their keys; a click picks one, the categories' key opens the
/// picker.
#[test]
fn news_scopes_and_layouts_are_pills() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    // The chart layout gives the list the full width the whole row needs.
    app.news_layout = NewsLayout::Chart;
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    let screen = draw(&mut app, 240, 40);
    let title = screen.lines().find(|l| l.contains("╭ News ")).unwrap();
    assert!(
        title.contains(" f  AAPL events market trending "),
        "{title}"
    );
    assert!(title.contains(" x  chart stacked side "), "{title}");
    press(&mut app, Button::NewsScope(NewsScope::Market));
    assert_eq!(app.news_scope, NewsScope::Market);
    draw(&mut app, 240, 40);
    press(&mut app, Button::NewsLayout(NewsLayout::Side));
    assert_eq!(app.news_layout, NewsLayout::Side);
    draw(&mut app, 240, 40);
    press(&mut app, Button::Key(Action::Categories));
    assert!(app.category_picker.open);
}

/// The Calendar filter and the Form 4 chart's window are pills too.
#[test]
fn calendar_filter_and_insider_window_are_pills() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Calendar);
    let screen = draw(&mut app, 160, 40);
    assert!(screen.contains(" f  all reports macro "), "{screen}");
    press(
        &mut app,
        Button::CalendarFilter(ui::calendar::Filter::Macro),
    );
    assert_eq!(app.calendar_filter, ui::calendar::Filter::Macro);

    let mut app = insider_app_with_chart();
    draw(&mut app, 160, 40);
    press(&mut app, Button::InsiderWindow(InsiderChartWindow::M12));
    assert_eq!(app.insider_chart, InsiderChartWindow::M12);
}

/// The watchlist names its keys in the corner; adding and finding are a
/// click away, removing a saved ticker stays a key.
#[test]
fn the_watchlist_names_its_keys_but_remove_takes_the_key() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Table);
    let screen = draw(&mut app, 160, 40);
    let title = screen.lines().find(|l| l.contains("Watchlist")).unwrap();
    assert!(title.contains(" a  add  d  remove  /  find "), "{title}");
    assert!(
        !app.hits
            .buttons
            .iter()
            .any(|(_, b)| *b == Button::Key(Action::RemoveTicker)),
        "remove is clickable"
    );
    press(&mut app, Button::Key(Action::AddTicker));
    assert!(app.prompt.open);
}

/// Earnings steps through the watchlist from its title.
#[test]
fn earnings_steps_tickers_from_its_title() {
    let (mut app, _cmds) = earnings_app(FULL_METRICS, "2026-11-17");
    let screen = draw(&mut app, 110, 32);
    assert!(screen.contains("Earnings  ←  NVDA  →"), "{screen}");
    press(&mut app, Button::Key(Action::Right));
    assert_eq!(app.earnings_symbol(), "AVGO");
}

/// The header names the keys to the settings and the help beside the
/// connection status, and a click opens either; narrow, the plates go
/// bare before the status loses them.
#[test]
fn the_header_names_settings_and_help() {
    let mut app = fake_app();
    let screen = draw(&mut app, 170, 40);
    let header = screen.lines().next().unwrap();
    assert!(header.contains("alphai: key set"), "{header}");
    assert!(
        header.trim_end().ends_with("s  settings  ?  help"),
        "{header}"
    );
    press(&mut app, Button::Key(Action::Help));
    assert!(app.help.open);
    app.help.open = false;
    draw(&mut app, 170, 40);
    press(&mut app, Button::Key(Action::Settings));
    assert!(app.settings.open);

    let mut app = fake_app();
    let screen = draw(&mut app, 80, 24);
    let header = screen.lines().next().unwrap();
    assert!(header.trim_end().ends_with("s   ?"), "{header}");
}

/// Without a key the status no longer says "(s)": the plate beside it
/// does.
#[test]
fn the_header_points_a_keyless_reader_at_the_plate() {
    let mut app = fake_app();
    app.alphai_enabled = false;
    let screen = draw(&mut app, 170, 40);
    let header = screen.lines().next().unwrap();
    assert!(header.contains("alphai: no key  s  settings"), "{header}");
    assert!(!header.contains("(s)"), "{header}");
}

#[test]
fn connect_follows_the_open_binding_and_clicks_in_each_keyless_panel() {
    let mut app = fake_app();
    app.alphai_enabled = false;
    app.keymap = crate::keymap::Keymap::from_config([("open", vec!["w"])], &mut Vec::new());
    for view in [
        ui::ViewId::Split,
        ui::ViewId::News,
        ui::ViewId::Insider,
        ui::ViewId::Earnings,
        ui::ViewId::Calendar,
        ui::ViewId::Radar,
    ] {
        app.view_idx = ui::view_index(view);
        let screen = draw(&mut app, 80, 24);
        assert!(screen.contains("w  Connect AlphAI"), "{screen}");
        let button = button(&app, Button::Key(Action::Open));
        let row = screen.lines().nth(usize::from(button.y)).unwrap();
        let label: String = row
            .chars()
            .skip(usize::from(button.x))
            .take(usize::from(button.width))
            .collect();
        assert_eq!(label.trim(), "w  Connect AlphAI", "{screen}");
        press(&mut app, Button::Key(Action::Open));
        assert!(app.prompt.open && app.prompt.kind == crate::app::PromptKind::AlphaiKey);
        super::press(&mut app, KeyCode::Esc);
        super::press(&mut app, KeyCode::Enter);
        assert!(!app.prompt.open);
        super::press(&mut app, KeyCode::Char('w'));
        assert!(app.prompt.open);
        super::press(&mut app, KeyCode::Esc);
    }
    app.view_idx = ui::view_index(ui::ViewId::Portfolio);
    super::press(&mut app, KeyCode::Char('w'));
    assert!(!app.prompt.open);
}

/// The chart's corner names the kinds of news mark it draws, in the marks'
/// own accent, and only those; with the marks off the key goes too.
#[test]
fn the_chart_legend_names_the_marks_on_screen() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![
                article_at("Apple wins the appeal", 1_700_006_000, 9, "positive"),
                article_at("A supplier walks away", 1_700_001_900, 8, "negative"),
            ],
            None,
            None,
        ),
    );
    let screen = draw(&mut app, 160, 40);
    let row = screen
        .lines()
        .find(|l| l.contains("Last bar"))
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(row.trim_end().ends_with("▲ bullish  ▼ bearish │"), "{row}");
    assert!(!row.contains("neutral"), "{row}");

    app.show_news_markers = false;
    let screen = draw(&mut app, 160, 40);
    assert!(!screen.contains("bullish"), "{screen}");

    // The line chart draws every mark as a dot, and says so.
    app.show_news_markers = true;
    app.chart_style = crate::app::ChartStyle::Line;
    let screen = draw(&mut app, 160, 40);
    assert!(screen.contains("• news"), "{screen}");
}

/// The pre-market shade is named in the corner with a swatch of its own
/// color, when the window shows it.
#[test]
fn the_chart_legend_names_the_session_shade() {
    use crate::domain::PriceFeed;
    let mut app = empty_app(vec!["AAPL".into()]);
    app.view_idx = ui::view_index(ui::ViewId::Chart);
    // The live session badge can also say " pre " while this test runs.
    // Only the chart legend has a color swatch next to that label.
    app.show_rail = false;
    app.sessions = Sessions::Extended;
    app.interval = Interval::M5;
    app.show_news_markers = false;
    // 04:00 to 06:00 ET: pre-market only.
    let first = chrono::DateTime::parse_from_rfc3339("2026-09-14T08:00:00Z")
        .unwrap()
        .timestamp();
    let candles: Vec<_> = (0..24)
        .map(|i| Candle {
            ts: first + i * 300,
            open: 100.0,
            high: 100.3,
            low: 99.8,
            close: 100.2,
            feed: PriceFeed::Yahoo,
            ..Default::default()
        })
        .collect();
    app.data.insert(
        "AAPL".into(),
        TickerData {
            quote: plain_quote("AAPL", 100.0, None, Some("USD")),
            candles,
        },
    );
    let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
    terminal.draw(|f| ui::draw(f, &mut app)).unwrap();
    let buf = terminal.backend().buffer().clone();
    let screen = buf
        .content()
        .chunks(160)
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect::<Vec<_>>();
    let (y, row) = screen
        .iter()
        .enumerate()
        .find(|(_, l)| l.contains(" pre "))
        .unwrap_or_else(|| panic!("{}", screen.join("\n")));
    assert!(!row.contains(" post "), "{row}");
    let x = row[..row.find(" pre ").unwrap()].chars().count() as u16;
    assert_eq!(buf[(x - 1, y as u16)].bg, app.theme.pre_market_bg, "{row}");
}

fn buffer_at(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| ui::draw(f, app)).unwrap();
    terminal.backend().buffer().clone()
}

/// The ANSI theme has no surface color: tinted panels on it keep a blank
/// frame rather than quadrant glyphs in the terminal's foreground.
#[test]
fn borderless_panels_on_the_ansi_theme_draw_no_frame_glyphs() {
    let mut app = fake_app();
    app.theme.panels = crate::theme::Panels::Surface;
    app.view_idx = ui::view_index(ui::ViewId::Table);
    let buf = buffer_at(&mut app, 110, 32);
    let frames: Vec<_> = buf
        .content()
        .iter()
        .filter(|c| ["▗", "▖", "▝", "▘", "▐", "▌"].contains(&c.symbol()))
        .collect();
    assert!(frames.is_empty(), "{} frame glyphs", frames.len());
}

/// Title text with no color of its own must not take the surface color of
/// the frame it sits on, or it vanishes into the tab.
#[test]
fn borderless_titles_stay_readable_on_their_tab() {
    let mut app = fake_app();
    app.theme.panels = crate::theme::Panels::Surface;
    app.theme.surface = Color::Rgb(0x28, 0x28, 0x28);
    for view in [ui::ViewId::Split, ui::ViewId::News, ui::ViewId::Chart] {
        app.view_idx = ui::view_index(view);
        let buf = buffer_at(&mut app, 160, 40);
        let hidden = buf
            .content()
            .iter()
            .filter(|c| c.bg == app.theme.surface && c.fg == app.theme.surface)
            .filter(|c| c.symbol().chars().any(char::is_alphanumeric))
            .count();
        assert_eq!(hidden, 0, "{view:?}: {hidden} letters in the surface color");
    }
}

/// When the News title is too narrow for the layout switch, its key comes
/// back to the footer: it is always somewhere on screen.
#[test]
fn the_layout_key_is_always_on_screen() {
    let mut app = fake_app();
    app.view_idx = ui::view_index(ui::ViewId::News);
    app.news_categories = crate::category::Categories::only([0]);
    app.feeds.insert(
        "AAPL".into(),
        FeedBundle::new(
            vec![article("Apple beats expectations", "AAPL", 9, "positive")],
            None,
            None,
        ),
    );
    for (width, height) in [(100, 30), (110, 32), (160, 40)] {
        let screen = draw(&mut app, width, height);
        let footer = screen.lines().last().unwrap();
        let title = screen.lines().find(|l| l.contains(" News ")).unwrap();
        assert!(
            title.contains(" x ") || footer.contains("x  layout"),
            "{width}x{height}:\n{title}\n{footer}"
        );
    }
}

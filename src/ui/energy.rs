// SPDX-License-Identifier: GPL-3.0-only
//! Energy use of a plug that measures it (EnergyScreen.kt): today by the hour, the last 7 and 30 days by
//! the day, the last 12 months by the month, from the plug's own memory. Tap a bar for its value; export
//! the graph as a CSV file. Only reads; nothing on the plug changes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::data::{devices, prefs};
use crate::i18n::{f, t};
use crate::rt;
use crate::tapo::energy::{Bar, Range, Series};
use crate::ui::device::stat_row;
use crate::ui::util::{error_message, num};
use crate::ui::widgets;
use crate::ui::window::Window;

fn range_label(r: Range) -> &'static str {
    match r {
        Range::Today => t("Today"),
        Range::Week => t("7 days"),
        Range::Month => t("30 days"),
        Range::Year => t("12 months"),
    }
}

fn kwh_text(wh: f64) -> String {
    if wh < 1000.0 { format!("{} Wh", num(wh, 0)) } else { format!("{} kWh", num(wh / 1000.0, 2)) }
}

fn gdate(b: &Bar) -> Option<glib::DateTime> {
    let d = b.start.date;
    glib::DateTime::from_local(d.year, d.month as i32, d.day as i32, b.start.hour as i32, 0, 0.0).ok()
}

fn fmt(b: &Bar, pattern: &str) -> String {
    gdate(b).map(|d| crate::i18n::format_date(&d, pattern)).unwrap_or_default()
}

/// The bar's own label under the chart, and in full when it's tapped.
fn bar_label(range: Range, b: &Bar, full: bool) -> String {
    match range {
        Range::Today => {
            if full {
                format!("{:02}:00–{:02}:00", b.start.hour, (b.start.hour + 1) % 24)
            } else {
                b.start.hour.to_string()
            }
        }
        Range::Week => {
            if full {
                format!("{} {}", fmt(b, "%A"), b.start.date.day)
            } else {
                fmt(b, "%a")
            }
        }
        Range::Month => {
            if full {
                format!("{} {}", b.start.date.day, fmt(b, "%b"))
            } else {
                b.start.date.day.to_string()
            }
        }
        Range::Year => {
            if full {
                format!("{} {}", fmt(b, "%B"), b.start.date.year)
            } else {
                fmt(b, "%b").chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()
            }
        }
    }
}

pub fn stat(label: &str, value: &str, sub: Option<&str>) -> gtk::Widget {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.add_css_class("stat-card");
    b.set_hexpand(true);
    b.append(&gtk::Label::builder().label(label.to_uppercase()).xalign(0.0).css_classes(["stat-label"]).build());
    b.append(&gtk::Label::builder().label(value).xalign(0.0).css_classes(["stat-value"]).build());
    // (Whole: where "18:00–19:00" has no room the two tiles stand below each other, see stat_row.)
    b.append(&gtk::Label::builder().label(sub.unwrap_or(" ")).xalign(0.0).css_classes(["meta"]).build());
    b.upcast()
}

fn chart(s: &Series, selected: Rc<Cell<Option<usize>>>, on_tap: Rc<dyn Fn()>) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let max = s.bars.iter().map(|b| b.wh.unwrap_or(0.0)).fold(0.0, f64::max).max(1.0);
    b.append(&gtk::Label::builder().label(kwh_text(max)).xalign(0.0).css_classes(["meta"]).build());
    let area = gtk::DrawingArea::builder().content_height(200).hexpand(true).build();
    area.set_tooltip_text(Some(&f("Energy use, {a0}: {a1} in all. Tap a bar for its value.", &[("a0", &range_label(s.range)), ("a1", &kwh_text(s.total_wh()))])));
    let bars: Vec<Option<f64>> = s.bars.iter().map(|b| b.wh).collect();
    let sel = selected.clone();
    area.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let n = bars.len().max(1) as f64;
        let slot = w / n;
        let gap = (slot * 0.22).min(6.0);
        let bw = (slot - gap).max(1.0);
        // BarChart: gridlines and empty slots in the raised tone, bars in the progress fill, the tapped one in the accent.
        let pal = crate::theme::palette();
        let set = |c: crate::theme::Rgb| cr.set_source_rgb(c.0 as f64, c.1 as f64, c.2 as f64);
        set(pal.raised);
        cr.set_line_width(1.0);
        cr.move_to(0.0, 0.5);
        cr.line_to(w, 0.5);
        cr.move_to(0.0, h - 0.5);
        cr.line_to(w, h - 0.5);
        let _ = cr.stroke();
        for (i, v) in bars.iter().enumerate() {
            let x = i as f64 * slot + gap / 2.0;
            match v {
                None => {
                    set(pal.raised);
                    cr.rectangle(x, h - 2.0, bw, 2.0);
                    let _ = cr.fill();
                }
                Some(v) => {
                    let bh = (v / max * h).max(if *v > 0.0 { 2.0 } else { 0.0 });
                    set(if sel.get() == Some(i) { pal.accent } else { pal.progress_fill });
                    crate::ui::device::rounded(cr, x, h - bh, bw, bh, (bw / 2.0).min(3.0));
                    let _ = cr.fill();
                }
            }
        }
    });
    let click = gtk::GestureClick::new();
    let n = s.bars.len();
    let a2 = area.clone();
    click.connect_released(move |_, _, x, _| {
        let w = a2.width().max(1) as f64;
        let i = ((x / w * n as f64) as usize).min(n.saturating_sub(1));
        selected.set(if selected.get() == Some(i) { None } else { Some(i) });
        on_tap();
    });
    area.add_controller(click);
    b.append(&area);
    // A few labels under the chart, evenly spaced.
    let every = match s.range {
        Range::Today => 6,
        Range::Week => 1,
        Range::Month => 5,
        Range::Year => 1,
    };
    // Each label spans the bars up to the next one, so 24 hour columns never ask for more width than
    // a phone has (a label in each column did, with longer hour labels in some languages).
    let labels = gtk::Grid::builder().column_homogeneous(true).build();
    for (i, bar) in s.bars.iter().enumerate().step_by(every.max(1)) {
        let l = gtk::Label::builder().label(bar_label(s.range, bar, false)).xalign(0.0).css_classes(["meta"]).build();
        // (Seven days in French, "jeu. ven. sam.", made the page wider than the screen in large text.)
        let (span, all) = (every.min(n - i) as i32, n as i32);
        crate::ui::fit::when_sized(&l, move |l, width| widgets::word_fits(l, (width.min(720) - 40) * span / all - 3));
        labels.attach(&l, i as i32, 0, span, 1);
    }
    b.append(&labels);
    b
}

pub fn open(win: &Window, id: &str) {
    let range = Rc::new(Cell::new(Range::Today));
    let series: Rc<RefCell<Option<Series>>> = Rc::new(RefCell::new(None));
    let body = widgets::column();
    // Four equal buttons across, as on Android; two and two in large text, or their words would have to be small.
    let across = if gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() > 115 * 1024) { 2 } else { 4 };
    let chips = gtk::Grid::builder().column_spacing(6).row_spacing(6).column_homogeneous(true).margin_start(20).margin_end(20).margin_top(8).margin_bottom(4).css_classes(["segmented"]).build();
    // Four long names (French) don't fit at the usual size: a little smaller then.
    if across == 4 && Range::ALL.iter().map(|r| range_label(*r).chars().count()).sum::<usize>() as i32 > 32 * 98304 / gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()).max(98304) {
        chips.add_css_class("tight");
    }
    let mut first: Option<gtk::ToggleButton> = None;
    for (i, r) in (0..).zip(Range::ALL) {
        let tb = gtk::ToggleButton::builder().child(&gtk::Label::builder().label(range_label(r)).ellipsize(gtk::pango::EllipsizeMode::End).build()).active(r == Range::Today).build();
        if let Some(f) = &first {
            tb.set_group(Some(f));
        } else {
            first = Some(tb.clone());
        }
        chips.attach(&tb, i % across, i / across, 1, 1);
    }
    body.append(&chips);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
    content.set_margin_start(20);
    content.set_margin_end(20);
    content.set_margin_top(6);
    body.append(&content);
    let foot = widgets::text(t("Read from the plug's own energy memory, on your network. Reading it never switches the plug or changes anything on it. Hours and days follow the plug's clock."), &["group-footer"]);
    body.append(&foot);
    let (page, header) = widgets::page(t("Energy use"), &widgets::scroll(&body));
    let export = widgets::icon_button("document-save-symbolic", t("Export as CSV"), {
        let (series, w) = (series.clone(), win.clone());
        move |_| {
            let Some(s) = series.borrow().clone() else { return };
            let day = glib::DateTime::now_local().ok().and_then(|d| d.format("%Y-%m-%d").ok()).map(|s| s.to_string()).unwrap_or_default();
            let d = gtk::FileDialog::builder().title(t("Export as CSV")).initial_name(format!("tapoctrl-energy-{}-{day}.csv", s.range.key())).build();
            crate::ui::lock::expect_return();
            let w2 = w.clone();
            d.save(Some(w.widget()), gtk::gio::Cancellable::NONE, move |r| {
                let Ok(file) = r else { return };
                let p = prefs::load();
                let text = crate::tapo::energy::csv(&s, p.tariff_per_kwh(), &p.currency);
                let ok = file.path().is_some_and(|path| crate::data::save_as::write(&path, text.as_bytes()).is_ok());
                w2.toast(if ok { t("CSV file saved") } else { t("Couldn't save the CSV file") });
            });
        }
    });
    export.set_sensitive(false);
    header.pack_end(&export);
    let attempt = Rc::new(Cell::new(0u32));
    let selected: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    // Shows what's loaded (or the error), with the stats and the chart.
    let show: Rc<dyn Fn(Option<Result<(), String>>)> = {
        let self_ref: Rc<RefCell<Option<Rc<dyn Fn(Option<Result<(), String>>)>>>> = Rc::new(RefCell::new(None));
        // It holds itself: let go once the screen is closed (release.rs).
        {
            let c = self_ref.clone();
            crate::ui::release::on_close(&content, move || {
                c.take();
            });
        }
        let (content, series, selected, export) = (content.clone(), series.clone(), selected.clone(), export.clone());
        let sr = self_ref.clone();
        let f: Rc<dyn Fn(Option<Result<(), String>>)> = Rc::new(move |state| {
            widgets::clear_box(&content);
            let s = series.borrow().clone();
            export.set_sensitive(s.as_ref().is_some_and(|s| s.has_data()));
            match state {
                None => content.append(&widgets::loading()),
                Some(Err(msg)) => {
                    let w = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                    w.add_css_class("banner");
                    w.add_css_class("error");
                    w.set_margin_start(0);
                    w.set_margin_end(0);
                    w.append(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
                    let l = widgets::text(&msg, &[]);
                    l.set_hexpand(true);
                    w.append(&l);
                    content.append(&w);
                    let again = gtk::Button::builder().label(t("Try again")).css_classes(["flat", "accent-text"]).halign(gtk::Align::Start).build();
                    again.connect_clicked(|_| {
                        if let Some(r) = RETRY.with(|r| r.borrow().as_ref().and_then(|w| w.upgrade())) {
                            r();
                        }
                    });
                    content.append(&again);
                }
                Some(Ok(())) => {
                    let Some(s) = s else { return };
                    let p = prefs::load();
                    let cost = |wh: f64| p.tariff_per_kwh().map(|pr| format!("{} {}", num(wh / 1000.0 * pr, 2), p.currency));
                    let total = s.total_wh();
                    let sel = selected.get().and_then(|i| s.bars.get(i)).cloned();
                    let shown = sel.clone().or_else(|| s.peak().cloned());
                    content.append(&stat_row(
                        stat(t("Total"), &kwh_text(total), cost(total).as_deref()),
                        stat(if sel.is_some() { t("Selected") } else { t("Highest") }, &shown.as_ref().and_then(|b| b.wh).map(kwh_text).unwrap_or_else(|| "–".into()), shown.as_ref().map(|b| bar_label(s.range, b, true)).as_deref()),
                    ));
                    if !s.has_data() {
                        content.append(&widgets::text(t("The plug has no energy recorded for this period yet."), &["dim-label"]));
                    } else {
                        let sr2 = sr.clone();
                        content.append(&chart(&s, selected.clone(), Rc::new(move || {
                            if let Some(f) = { let v = sr2.borrow().clone(); v } {
                                f(Some(Ok(())));
                            }
                        })));
                    }
                }
            }
        });
        self_ref.replace(Some(f.clone()));
        f
    };
    // Reads only: get_energy_data (or get_energy_usage on older firmware), through the read-only path.
    let load: Rc<dyn Fn()> = {
        let (id, range, series, show, attempt, selected) = (id.to_string(), range.clone(), series.clone(), show.clone(), attempt.clone(), selected.clone());
        Rc::new(move || {
            let n = attempt.get() + 1;
            attempt.set(n);
            series.replace(None);
            selected.set(None);
            show(None);
            let (id, range, series, show, attempt) = (id.clone(), range.get(), series.clone(), show.clone(), attempt.clone());
            rt::spawn_local(async move {
                let r = devices::energy_history(&id, range).await;
                if attempt.get() != n {
                    return;
                }
                match r {
                    Ok(s) => {
                        series.replace(Some(s));
                        show(Some(Ok(())));
                    }
                    Err(e) => show(Some(Err(error_message(&e)))),
                }
            });
        })
    };
    // "Try again" in the error view runs the same load.
    {
        let l2 = load.clone();
        RETRY.with(|r| r.replace(Some(crate::ui::release::tie(&content, l2))));
    }
    // The range chips.
    {
        let mut c = chips.first_child();
        let mut i = 0;
        while let Some(w) = c {
            if let Some(tb) = w.downcast_ref::<gtk::ToggleButton>() {
                let (r, range, load) = (Range::ALL[i], range.clone(), load.clone());
                tb.connect_toggled(move |tb| {
                    if tb.is_active() && range.get() != r {
                        range.set(r);
                        load();
                    }
                });
                i += 1;
            }
            c = w.next_sibling();
        }
    }
    load();
    win.push(&page);
}

thread_local! {
    static RETRY: RefCell<Option<std::rc::Weak<dyn Fn()>>> = const { RefCell::new(None) };
}

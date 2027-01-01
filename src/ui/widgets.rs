// SPDX-License-Identifier: GPL-3.0-only
//! Ctrl building blocks shared by every screen (Ui.kt, Signal.kt): pages with a header, groups of
//! rows with a label and footer, switches, choices, confirmations, empty and error states, chips and
//! progress bars.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;

use crate::i18n::t;
use crate::ui::window::Window;


// ---------------------------------------------------------------- pages

/// Smaller letters when the widest word of `l` is wider than `room`.
pub fn word_fits(l: &gtk::Label, room: i32) {
    l.set_attributes(None);
    l.set_wrap_mode(gtk::pango::WrapMode::Word);
    let mut scale = 1.0;
    for _ in 0..3 {
        let word = l.measure(gtk::Orientation::Horizontal, -1).0;
        if word <= room || room <= 0 {
            break;
        }
        scale = f64::max(scale * room as f64 / word as f64 * 0.98, 0.65);
        let small = gtk::pango::AttrList::new();
        small.insert(gtk::pango::AttrFloat::new_scale(scale));
        l.set_attributes(Some(&small));
    }
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
}

/// The title of a top bar: up to three lines at large text, two else, then "…". A word that alone is wider than the room
/// the buttons leave gets smaller letters first, and breaks only when they'd be too small. `bar`: what stands in the bar.
pub fn title_fits(title: &gtk::Label, bar: &adw::HeaderBar) {
    fn fit(l: &gtk::Label, room: i32) {
        use gtk::pango::{AttrFloat, AttrList, EllipsizeMode, WrapMode};
        l.set_attributes(None);
        if room <= 0 {
            return;
        }
        l.set_lines(if gtk::Settings::default().is_some_and(|s| s.gtk_xft_dpi() > 98304) { 3 } else { 2 });
        l.set_ellipsize(EllipsizeMode::None);
        l.set_wrap_mode(WrapMode::Word);
        let mut scale = 1.0;
        for _ in 0..3 {
            let word = l.measure(gtk::Orientation::Horizontal, -1).0;
            if word <= room {
                break;
            }
            scale = f64::max(scale * room as f64 / word as f64 * 0.98, 0.65);
            let small = AttrList::new();
            small.insert(AttrFloat::new_scale(scale));
            l.set_attributes(Some(&small));
        }
        l.set_wrap_mode(WrapMode::WordChar);
        l.set_ellipsize(EllipsizeMode::End);
    }
    // (The bar's own padding, and the gaps between what stands in it.)
    fn beside(l: &gtk::Label, bar: &adw::HeaderBar) -> i32 {
        fn walk(w: &gtk::Widget, title: &gtk::Widget) -> i32 {
            if w == title || !w.is_visible() {
                return 0;
            }
            if w.is::<gtk::Button>() || w.is::<gtk::MenuButton>() {
                return w.measure(gtk::Orientation::Horizontal, -1).1 + 7;
            }
            let (mut sum, mut c) = (0, w.first_child());
            while let Some(x) = c {
                sum += walk(&x, title);
                c = x.next_sibling();
            }
            sum
        }
        walk(bar.upcast_ref(), l.upcast_ref()) + 40
    }
    let b = bar.downgrade();
    let again = move |l: &gtk::Label, width: i32| {
        if let Some(b) = b.upgrade().filter(|_| width > 0) {
            fit(l, width - beside(l, &b));
        }
    };
    let b2 = again.clone();
    crate::ui::fit::when_sized(title, move |l, width| again(l, width));
    title.connect_label_notify(move |l| {
        if l.is_mapped() {
            b2(l, l.root().map_or(0, |r| r.width()));
        }
    });
}

/// A pushed screen with Android's top bar (ScreenTopBar): a 44 square back button with a thin edge,
/// the title on the left (titleLarge, follows the page's title), actions on the right (pack_end on the
/// returned header). `content` goes below (put it in [scroll] yourself when it should scroll).
pub fn page(title: &str, content: &impl IsA<gtk::Widget>) -> (adw::NavigationPage, adw::HeaderBar) {
    let header = adw::HeaderBar::builder().show_back_button(false).show_start_title_buttons(false).show_end_title_buttons(false).css_classes(["ctrl-backbar"]).build();
    header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    let back = gtk::Button::builder().icon_name("go-previous-symbolic").tooltip_text(t("Back")).css_classes(["square-button"]).valign(gtk::Align::Center).action_name("navigation.pop").build();
    header.pack_start(&back);
    let tl = gtk::Label::builder().label(title).xalign(0.0).max_width_chars(26 * 98304 / gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()).max(98304)).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).natural_wrap_mode(gtk::NaturalWrapMode::None).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["back-title"]).valign(gtk::Align::Center).build();
    header.pack_start(&tl);
    crate::ui::title_slot::one_line(&tl);
    title_fits(&tl, &header);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(content));
    let page = adw::NavigationPage::builder().title(if title.is_empty() { "TapoCtrl" } else { title }).child(&tv).build();
    // Pages that learn their name later (a device's) set the page title; the bar follows it.
    page.connect_title_notify(move |p| tl.set_label(&p.title()));
    (page, header)
}

/// A light tick through feedbackd, as Android's haptic feedback ("button-pressed", "button-released").
pub fn haptic(event: &'static str) {
    crate::haptic::haptic(crate::app_id(), event);
}

/// A vertical box in a scrolled, width-clamped column (the usual screen body).
pub fn scroll(body: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let clamp = adw::Clamp::builder().maximum_size(720).tightening_threshold(560).child(body).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&clamp).build()
}

/// A vertical box for a screen body, with the usual bottom padding.
pub fn column() -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
    b.set_margin_bottom(24);
    b
}

/// Big tab title ("Movies").
pub fn tab_title(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes(["tab-title"]).build()
}

/// Mono, upper-case section label in the muted colour.
pub fn label(text: &str) -> gtk::Label {
    gtk::Label::builder().label(text.to_uppercase()).xalign(0.0).css_classes(["ctrl-label"]).ellipsize(gtk::pango::EllipsizeMode::End).build()
}

// ---------------------------------------------------------------- groups and rows

/// A group of rows: optional label above, a rounded list, optional footer below.
#[derive(Clone)]
pub struct Group {
    pub root: gtk::Box,
    pub list: gtk::ListBox,
    footer: gtk::Label,
}

impl Group {
    pub fn new(title: Option<&str>) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let title_l = label(title.unwrap_or(""));
        title_l.add_css_class("group-title");
        // (It has the whole width: a long one goes on in a second line in large text.)
        title_l.set_ellipsize(gtk::pango::EllipsizeMode::None);
        title_l.set_wrap(true);
        title_l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        title_l.set_visible(title.is_some());
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        list.add_css_class("group-body");
        let footer = gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["group-footer"]).visible(false).build();
        root.append(&title_l);
        root.append(&list);
        root.append(&footer);
        root.set_margin_top(if title.is_some() { 0 } else { 14 });
        Self { root, list, footer }
    }
    pub fn with_footer(self, text: &str) -> Self {
        self.set_footer(Some(text));
        self
    }
    pub fn set_footer(&self, text: Option<&str>) {
        self.footer.set_label(text.unwrap_or(""));
        self.footer.set_visible(text.is_some_and(|t| !t.is_empty()));
    }
    /// Adds a row (any widget).
    pub fn add(&self, w: &impl IsA<gtk::Widget>) {
        self.list.append(w);
    }
    pub fn clear(&self) {
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
    }

}

/// A row's icon in its small rounded tile (GroupRow: 36, corners 12, icon 18, the raised tone).
pub fn row_tile(name: &str) -> gtk::Image {
    let i = gtk::Image::from_icon_name(name);
    i.add_css_class("row-tile");
    i.set_valign(gtk::Align::Center);
    i
}

fn prefix_icon(row: &adw::ActionRow, icon: Option<&str>) {
    if let Some(i) = icon {
        row.add_prefix(&row_tile(i));
    }
}

/// A row with a title and optional subtitle and icon. Not tappable.
pub fn row(title: &str, subtitle: Option<&str>, icon: Option<&str>) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(title)).build();
    if let Some(s) = subtitle.filter(|s| !s.is_empty()) {
        r.set_subtitle(&glib::markup_escape_text(s));
    }
    r.set_subtitle_lines(if large_text() { 0 } else { 4 });
    prefix_icon(&r, icon);
    r
}

/// A tappable row with a chevron.
pub fn nav_row(title: &str, subtitle: Option<&str>, icon: Option<&str>, on: impl Fn() + 'static) -> adw::ActionRow {
    let r = row(title, subtitle, icon);
    r.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    r.set_activatable(true);
    r.connect_activated(move |_| on());
    r
}

/// A tappable row without a chevron.
pub fn button_row(title: &str, subtitle: Option<&str>, icon: Option<&str>, on: impl Fn() + 'static) -> adw::ActionRow {
    let r = row(title, subtitle, icon);
    r.set_activatable(true);
    r.connect_activated(move |_| on());
    r
}

/// A row with a value on the right (details tables).
pub fn value_row(title: &str, value: &str) -> adw::ActionRow {
    let r = adw::ActionRow::builder().title(glib::markup_escape_text(title)).build();
    let v = gtk::Label::builder().label(value).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(1.0).selectable(true).css_classes(["dim-label"]).build();
    v.set_max_width_chars(28);
    // Short values keep to one line instead of being squeezed letter by letter.
    v.set_width_chars(value.chars().count().min(18) as i32 + 1);
    r.add_suffix(&v);
    r
}

/// A switch row; `on` gets the new value when you flip it.
pub fn switch_row(title: &str, subtitle: Option<&str>, icon: Option<&str>, active: bool, on: impl Fn(bool) + 'static) -> adw::SwitchRow {
    let r = adw::SwitchRow::builder().title(glib::markup_escape_text(title)).active(active).build();
    if let Some(s) = subtitle.filter(|s| !s.is_empty()) {
        r.set_subtitle(&glib::markup_escape_text(s));
    }
    if let Some(i) = icon {
        r.add_prefix(&row_tile(i));
    }
    r.connect_active_notify(move |r| {
        // A light tick when flipped, like the system switches (islandToggle).
        haptic(if r.is_active() { crate::haptic::ON } else { crate::haptic::OFF });
        on(r.is_active())
    });
    r
}

/// A row showing the current choice; tapping it opens [choose].
pub fn choice_row<T: Clone + PartialEq + 'static>(win: &Window, title: &str, icon: Option<&str>, options: Vec<(T, String)>, selected: T, on: impl Fn(T) + 'static) -> adw::ActionRow {
    let current = options.iter().find(|(v, _)| *v == selected).map(|(_, l)| l.clone()).unwrap_or_default();
    let r = row(title, Some(&current), icon);
    r.add_suffix(&gtk::Image::from_icon_name("pan-down-symbolic"));
    r.set_activatable(true);
    let state = Rc::new(RefCell::new(selected));
    let on = Rc::new(on);
    let (w, t2) = (win.clone(), title.to_string());
    r.connect_activated(move |row| {
        let (row, state, on, options) = (row.clone(), state.clone(), on.clone(), options.clone());
        let sel = state.borrow().clone();
        choose(&w, &t2, None, options.clone(), Some(sel), move |v| {
            row.set_subtitle(&glib::markup_escape_text(&options.iter().find(|(x, _)| *x == v).map(|(_, l)| l.clone()).unwrap_or_default()));
            state.replace(v.clone());
            on(v);
        });
    });
    r
}


// ---------------------------------------------------------------- dialogs

/// A bottom sheet / dialog listing `options`; the chosen one goes to `on` (ChoiceSheet).
pub fn choose<T: Clone + PartialEq + 'static>(win: &Window, title: &str, body: Option<&str>, options: Vec<(T, String)>, selected: Option<T>, on: impl Fn(T) + 'static) {
    let d = adw::Dialog::builder().title(title).content_width(420).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let on = Rc::new(on);
    let mut group: Option<gtk::CheckButton> = None;
    for (v, l) in options {
        let r = adw::ActionRow::builder().title(glib::markup_escape_text(&l)).activatable(true).build();
        let check = gtk::CheckButton::new();
        if let Some(g) = &group {
            check.set_group(Some(g));
        } else {
            group = Some(check.clone());
        }
        check.set_active(selected.as_ref() == Some(&v));
        check.set_can_target(false);
        r.add_prefix(&check);
        let (d, on) = (d.clone(), on.clone());
        r.connect_activated(move |_| {
            d.close();
            on(v.clone());
        });
        list.append(&r);
    }
    let body_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body_box.set_margin_start(12);
    body_box.set_margin_end(12);
    body_box.set_margin_bottom(18);
    if let Some(b) = body {
        body_box.append(&gtk::Label::builder().label(b).wrap(true).xalign(0.0).css_classes(["dim-label"]).build());
    }
    body_box.append(&list);
    let sc = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(560).child(&body_box).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&sc));
    d.set_child(Some(&tv));
    d.present(Some(win.widget()));
}

/// The buttons of a question show their whole text, on two lines when it's long in large text.
pub fn whole_buttons(w: &gtk::Widget) {
    if let Some(l) = w.downcast_ref::<gtk::Button>().and_then(|b| b.child()).and_downcast::<gtk::Label>() {
        l.set_ellipsize(gtk::pango::EllipsizeMode::None);
        l.set_wrap(true);
        l.set_justify(gtk::Justification::Center);
        // (The dialog counts with one line: the room for a second one is asked for when its width is known.)
        l.add_tick_callback(|l, _| {
            if l.width() == 0 {
                return gtk::glib::ControlFlow::Continue;
            }
            l.set_height_request(-1); // (what was asked for a longer text)
            l.set_height_request(l.measure(gtk::Orientation::Vertical, l.width()).1);
            gtk::glib::ControlFlow::Break
        });
        return;
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        whole_buttons(&ch);
        c = ch.next_sibling();
    }
}

/// Asks before doing something. `destructive` paints the confirm button red.
pub fn confirm(win: &Window, title: &str, body: Option<&str>, confirm_label: &str, destructive: bool, on: impl Fn() + 'static) {
    let d = adw::AlertDialog::new(Some(title), body);
    d.connect_map(|d| whole_buttons(d.upcast_ref()));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", confirm_label)]);
    d.set_response_appearance("ok", if destructive { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested });
    d.set_default_response(Some("cancel"));
    d.set_close_response("cancel");
    d.connect_response(None, move |_, r| {
        if r == "ok" {
            on();
        }
    });
    d.present(Some(win.widget()));
}

/// A message with an OK button.
pub fn message(win: &Window, title: &str, body: &str) {
    let d = adw::AlertDialog::new(Some(title), Some(body));
    d.add_response("ok", t("OK"));
    d.present(Some(win.widget()));
}

// ---------------------------------------------------------------- states

/// A centred message with an icon and optional button (MessageView).
pub fn empty(icon: &str, title: &str, body: Option<&str>) -> adw::StatusPage {
    let s = adw::StatusPage::builder().icon_name(icon).title(title).build();
    if let Some(b) = body {
        s.set_description(Some(&glib::markup_escape_text(b)));
    }
    s.add_css_class("compact");
    s
}

pub fn empty_with_button(icon: &str, title: &str, body: Option<&str>, button: &str, on: impl Fn() + 'static) -> adw::StatusPage {
    let s = empty(icon, title, body);
    let b = gtk::Button::builder().label(button).halign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
    b.connect_clicked(move |_| on());
    s.set_child(Some(&b));
    // As tall as its text: the page it stands in scrolls, and by itself it would shrink to its icon when there is
    // little height.
    if let Some(inner) = s.first_child().and_downcast::<gtk::ScrolledWindow>() {
        inner.set_vscrollbar_policy(gtk::PolicyType::Never);
    }
    s
}

pub fn loading() -> gtk::Widget {
    let s = adw::Spinner::new();
    s.set_size_request(40, 40);
    s.set_halign(gtk::Align::Center);
    s.set_valign(gtk::Align::Center);
    s.set_vexpand(true);
    s.set_margin_top(40);
    s.set_margin_bottom(40);
    s.upcast()
}


// ---------------------------------------------------------------- small pieces

/// A 6px progress bar; `kind` "" (light), "accent", "error" or "warning".
pub fn progress(fraction: f64, kind: &str) -> gtk::ProgressBar {
    let p = gtk::ProgressBar::builder().fraction(fraction.clamp(0.0, 1.0)).css_classes(["ctrl-progress"]).valign(gtk::Align::Center).build();
    if !kind.is_empty() {
        p.add_css_class(kind);
    }
    p
}

/// A wrapped body text label.
pub fn text(s: &str, css: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().label(s).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).xalign(0.0).build();
    for c in css {
        l.add_css_class(c);
    }
    l
}

/// Text so large (above 1.35 times) that what stands side by side goes under each other.
pub fn large_text() -> bool {
    gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi()) > 98304 * 27 / 20
}

/// The main call to action: accent fill, 52px tall.
pub fn cta(label: &str, icon: Option<&str>, on: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let b = gtk::Button::builder().css_classes(["cta"]).build();
    let content = adw::ButtonContent::builder().label(label).build();
    match icon {
        Some(i) => content.set_icon_name(i),
        // Without an icon AdwButtonContent still keeps room for one, and the label sat off-centre.
        None => {
            // The icon sits inside the content's own box.
            let mut w = content.first_child();
            while let Some(c) = w {
                if c.is::<gtk::Image>() {
                    c.set_visible(false);
                    break;
                }
                w = c.first_child();
            }
        }
    }
    b.set_child(Some(&content));
    crate::ui::fit::button(&b);
    b.connect_clicked(on);
    b
}

/// A header button with an icon and a tooltip.
pub fn icon_button(icon: &str, tooltip: &str, on: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let b = gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).css_classes(["flat"]).build();
    b.connect_clicked(on);
    b
}

/// A row of toggle chips, one per item, exactly one checked (server chips, filter chips).
pub fn chips<T: Clone + PartialEq + 'static>(items: Vec<(T, String)>, selected: Option<T>, on: impl Fn(T) + 'static) -> gtk::ScrolledWindow {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    b.add_css_class("filter-chips");
    b.set_margin_start(20);
    b.set_margin_end(20);
    b.set_margin_top(4);
    b.set_margin_bottom(6);
    let on = Rc::new(on);
    let mut first: Option<gtk::ToggleButton> = None;
    for (v, l) in items {
        let tb = gtk::ToggleButton::builder().label(l).build();
        if let Some(f) = &first {
            tb.set_group(Some(f));
        } else {
            first = Some(tb.clone());
        }
        tb.set_active(selected.as_ref() == Some(&v));
        let on = on.clone();
        tb.connect_toggled(move |tb| {
            if tb.is_active() {
                on(v.clone());
            }
        });
        b.append(&tb);
    }
    gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).hscrollbar_policy(gtk::PolicyType::External).child(&b).build()
}


/// Opens a web link in the browser.
pub fn open_url(win: &Window, url: &str) {
    crate::ui::lock::expect_return();
    let launcher = gtk::UriLauncher::new(url);
    launcher.launch(Some(win.widget()), gtk::gio::Cancellable::NONE, |_| {});
}

// ---------------------------------------------------------------- TapoCtrl pieces

/// "TapoCtrl": the wordmark at the top left of Home (CtrlWordmark), small and muted.
pub fn wordmark() -> gtk::Label {
    // Gives way to the buttons when the text is large (Android: weight(1f)), never wider than the bar.
    gtk::Label::builder().label("TapoCtrl").css_classes(["ctrl-wordmark-text"]).ellipsize(gtk::pango::EllipsizeMode::End).build()
}

/// Mono status word with the 8 px square dot after it ("PRINTING ■"). `class`: a colour class.
pub fn status_tag(text: &str, class: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    b.set_valign(gtk::Align::Center);
    // A state that fits in half the screen (a tile) shows whole on one line and is never broken or shortened. A longer one
    // ("Check certificate", and longer in other languages) takes more lines, and a word that is too long by itself
    // ("CONNECTING" in large text) gets smaller: it made the page wider than the screen.
    // (NaturalWrapMode::None: the label asks for its whole text's width and wraps only when the tile is narrower.)
    let dpi = gtk::Settings::default().map_or(98304, |s| s.gtk_xft_dpi());
    let letter = 6.6 * if dpi > 0 { dpi } else { 98304 } as f64 / 98304.0; // and 1 px between them: .status-text in style.css
    // 106: a tile on a screen 360 px wide, where "KEINE ANTWORT" at 1.3 times made the page wider than the screen.
    let room = if large_text() { 128.0 } else { 106.0 };
    let fits = |n: usize, gap: f64| n as f64 * (letter + gap) <= room;
    let long = text.contains(' ') && !fits(text.chars().count(), 1.0);
    let l = gtk::Label::builder().label(text.to_uppercase()).xalign(0.0).natural_wrap_mode(gtk::NaturalWrapMode::None).css_classes(["status-text"]).build();
    if long {
        l.add_css_class("status-long"); // no space between the letters: with it GTK breaks a text that fits, and its second line ran into the name
        l.set_wrap(true);
        l.set_wrap_mode(gtk::pango::WrapMode::Word);
        l.set_lines(if large_text() { 3 } else { 2 });
        l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    }
    let longest = text.split_whitespace().map(|w| w.chars().count()).max().unwrap_or(0);
    let gap = if long { 0.4 } else { 1.0 }; // a long state has no space between its letters
    if !fits(longest, gap) {
        let small = gtk::pango::AttrList::new();
        small.insert(gtk::pango::AttrFloat::new_scale((room / longest as f64 - gap) / letter));
        l.set_attributes(Some(&small));
    }
    let d = gtk::Box::builder().css_classes(["status-dot"]).valign(gtk::Align::Center).build();
    if !class.is_empty() {
        l.add_css_class(class);
        d.add_css_class(&format!("dot-{class}"));
    }
    b.append(&l);
    b.append(&d);
    b
}

/// A card: surface fill, hairline border, 22 px corners. Tappable when `on` is given.
pub fn card(child: &impl IsA<gtk::Widget>, on: Option<Box<dyn Fn()>>) -> gtk::Widget {
    let inner = gtk::Box::new(gtk::Orientation::Vertical, 0);
    inner.append(child);
    inner.add_css_class("ctrl-card");
    match on {
        Some(f) => {
            let b = gtk::Button::builder().child(&inner).css_classes(["card-button"]).build();
            // A button takes the tap on its way in, so before the buttons inside it: its turn comes after.
            for c in b.observe_controllers().iter::<glib::Object>().flatten() {
                if let Ok(g) = c.downcast::<gtk::GestureClick>() {
                    g.set_propagation_phase(gtk::PropagationPhase::Bubble);
                }
            }
            b.connect_clicked(move |_| f());
            b.set_margin_start(20);
            b.set_margin_end(20);
            b.set_margin_top(6);
            b.set_margin_bottom(6);
            b.upcast()
        }
        None => {
            inner.add_css_class("card-margin");
            inner.upcast()
        }
    }
}


/// The Pulse hero ring (CtrlHeroRing): one ring showing `fraction` in the accent, a sweep from the
/// accent to a lighter tint and back, over a soft glow, with `content` inside. 236 by 236 with an 18 wide
/// stroke; it moves from `from` to `fraction` over 0.9 s (animateFloatAsState, tween 900).
pub fn ring(from: f64, fraction: f64, content: &impl IsA<gtk::Widget>) -> gtk::Overlay {
    const SIZE: i32 = 236;
    const STROKE: f64 = 18.0;
    let o = gtk::Overlay::new();
    let area = gtk::DrawingArea::builder().content_width(SIZE).content_height(SIZE).halign(gtk::Align::Center).build();
    let shown = Rc::new(std::cell::Cell::new(from.clamp(0.0, 1.0)));
    let target = fraction.clamp(0.0, 1.0);
    let sh = shown.clone();
    let sg = shown.clone();
    area.set_draw_func(move |_, cr, w, h| {
        use std::f64::consts::{FRAC_PI_2, TAU};
        let pal = crate::theme::palette();
        let size = w.min(h) as f64;
        let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
        let r = size / 2.0 - (STROKE / 2.0 + 8.0);
        let set = |c: crate::theme::Rgb, a: f64| cr.set_source_rgba(c.0 as f64, c.1 as f64, c.2 as f64, a);
        set(pal.ring_track, 1.0);
        cr.set_line_width(STROKE);
        cr.arc(cx, cy, r, 0.0, TAU);
        let _ = cr.stroke();
        let sweep = sh.get() * TAU;
        if sweep <= 0.0 {
            return;
        }
        let start = -FRAC_PI_2;
        let light = pal.glow.lerp(crate::theme::Rgb(1.0, 1.0, 1.0), 0.45);
        // Drawn in short pieces so the colour runs round the ring: accent, lighter halfway, accent.
        cr.set_line_width(STROKE);
        let n = ((sweep / TAU) * 120.0).ceil().max(1.0) as usize;
        for i in 0..n {
            let a0 = start + sweep * i as f64 / n as f64;
            let a1 = start + sweep * (i + 1) as f64 / n as f64;
            let pos = ((a0 + a1) / 2.0 - start) / TAU;
            let f = 1.0 - (pos * 2.0 - 1.0).abs();
            set(pal.glow.lerp(light, f as f32), 1.0);
            cr.set_line_cap(if i > 0 && i + 1 < n { gtk::cairo::LineCap::Butt } else { gtk::cairo::LineCap::Round });
            cr.arc(cx, cy, r, a0, a1 + 0.002);
            let _ = cr.stroke();
        }
    });
    if (target - shown.get()).abs() > 1e-6 {
        let begin = std::time::Instant::now();
        let a2 = area.clone();
        let from = shown.get();
        area.add_tick_callback(move |_, _| {
            let p = (begin.elapsed().as_secs_f64() / 0.9).min(1.0);
            let eased = 1.0 - (1.0 - p).powi(3);
            shown.set(from + (target - from) * eased);
            a2.queue_draw();
            if p >= 1.0 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }
    // Drawn in the palette's colours: again when they change.
    let a3 = area.downgrade();
    crate::theme::on_change(move || {
        let Some(a) = a3.upgrade() else { return false };
        a.queue_draw();
        true
    });
    // The glow (CtrlHeroRing): the lit arc at 55% (35% in light mode) under the ring, blurred 14 like
    // Compose's blur(14.dp) (glow.rs).
    let glow = crate::ui::glow::Glow::new(&crate::ui::flat::Flat::new(&area), 14.0, move |cr, w, h| {
        let sweep = sg.get() * std::f64::consts::TAU;
        if sweep <= 0.0 {
            return;
        }
        let pal = crate::theme::palette();
        let c = pal.glow;
        let stroke = STROKE as f64;
        let r = w.min(h) as f64 / 2.0 - (stroke / 2.0 + 8.0);
        let start = -std::f64::consts::FRAC_PI_2;
        cr.set_source_rgba(c.0 as f64, c.1 as f64, c.2 as f64, if pal.dark { 0.55 } else { 0.35 });
        cr.set_line_width(stroke);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.arc(w as f64 / 2.0, h as f64 / 2.0, r, start, start + sweep);
        let _ = cr.stroke();
    });
    o.set_child(Some(&glow));
    let c = content.clone().upcast::<gtk::Widget>();
    c.set_halign(gtk::Align::Center);
    c.set_valign(gtk::Align::Center);
    c.set_margin_start(36);
    c.set_margin_end(36);
    o.add_overlay(&c);
    o.set_halign(gtk::Align::Center);
    o
}

/// For `ask_text`: any text but none.
pub fn some_text(text: &str) -> bool {
    !text.trim().is_empty()
}

/// Asks for one line of text; it can be saved only while `right` says so, and `on` gets it then.
pub fn ask_text(win: &Window, title: &str, body: Option<&str>, label: &str, initial: &str, confirm_label: &str, right: fn(&str) -> bool, on: impl Fn(String) + 'static) {
    let d = adw::AlertDialog::new(Some(title), body);
    let entry = adw::EntryRow::builder().title(label).text(initial).build();
    crate::ui::hint::fits(&entry);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    list.append(&entry);
    d.set_extra_child(Some(&list));
    d.add_responses(&[("cancel", t("Cancel")), ("ok", confirm_label)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("ok"));
    d.set_close_response("cancel");
    d.set_response_enabled("ok", right(initial));
    {
        let d2 = d.downgrade();
        entry.connect_changed(move |e| {
            let ok = right(&e.text());
            // (An empty field that needs a text isn't marked: nothing wrong stands there.)
            if ok || e.text().trim().is_empty() { e.remove_css_class("error") } else { e.add_css_class("error") }
            if let Some(d) = d2.upgrade() {
                d.set_response_enabled("ok", ok);
            }
        });
    }
    {
        let d2 = d.downgrade();
        entry.connect_entry_activated(move |_| {
            let Some(d2) = d2.upgrade() else { return };
            if d2.is_response_enabled("ok") {
                d2.emit_by_name::<()>("response", &[&"ok"]);
                d2.close();
            }
        });
    }
    let entry = entry.downgrade();
    let e = entry.clone();
    d.connect_response(None, move |_, r| {
        if let Some(e) = e.upgrade().filter(|_| r == "ok") {
            on(e.text().to_string());
        }
    });
    d.present(Some(win.widget()));
    glib::idle_add_local_once(move || {
        if let Some(e) = entry.upgrade() {
            e.grab_focus();
        }
    });
}


/// Removes every child of a box.
pub fn clear_box(b: &gtk::Box) {
    // The focus of what goes would move to the first button of the page, and the page would scroll there.
    if let Some(root) = b.root().filter(|r| r.focus().is_some_and(|w| w.is_ancestor(b))) {
        root.set_focus(None::<&gtk::Widget>);
    }
    while let Some(c) = b.first_child() {
        b.remove(&c);
        crate::ui::release::removed(&c);
    }
}

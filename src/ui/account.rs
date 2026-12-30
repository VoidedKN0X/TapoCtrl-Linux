// SPDX-License-Identifier: GPL-3.0-only
//! The Tapo account (AccountScreen.kt). The email and password are turned into the hashes the devices
//! check, on this phone, and only those are kept, encrypted with a key in the keyring. TapoCtrl never
//! sends them to TP-Link; only your devices see them, inside their encrypted logins.

use std::rc::Rc;

use adw::prelude::*;

use crate::data::{account, devices};
use crate::i18n::t;
use crate::rt;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

pub fn open(win: &Window) {
    let body = widgets::column();
    let (page, _) = widgets::page(t("Tapo account"), &widgets::scroll(&body));
    let saved = account::saved();
    if saved {
        let g = Group::new(None);
        let row = widgets::row(t("Saved on this phone"), Some(t("As hashes only, encrypted with a key in the phone's keyring")), Some("dialog-password-symbolic"));
        g.add(&row);
        let w = win.clone();
        let p2 = page.clone();
        let forget = widgets::button_row(t("Forget account"), None, Some("user-trash-symbolic"), move || {
            let (w2, p3) = (w.clone(), p2.clone());
            widgets::confirm(&w, t("Forget your Tapo account?"), Some(t("TapoCtrl deletes the saved hashes and their key. Your devices keep working, but TapoCtrl can't control them until you enter the account again.")), t("Forget account"), true, move || {
                crate::data::guard::ask_again();
                if !account::clear() {
                    w2.toast(t("This couldn't be saved. Is this phone's storage full?"));
                    return;
                }
                devices::reset_sessions();
                w2.close_page(&p3);
            });
        });
        forget.add_css_class("destructive-row");
        g.add(&forget);
        g.set_footer(Some(t("Neither your email nor your password is stored.")));
        body.append(&g.root);
        // Read once off the main thread: whether the saved account keeps the password.
        let (row, g) = (row.clone(), g.clone());
        rt::spawn_local(async move {
            if devices::blocking(account::keeps_password).await {
                row.set_subtitle(t("Hashes and your password, encrypted with a key in the phone's keyring"));
                g.set_footer(Some(t("Your email isn't stored. Your password is, encrypted, because you chose to keep it for older firmware.")));
            }
        });
    }
    let intro = widgets::text(if saved { t("To change the account (for example after changing your Tapo password), enter it again.") } else { t("Your plugs, bulbs and cameras check the Tapo account they were set up with. Enter its email and password once. TapoCtrl turns them into the hashes the devices check, keeps only those, and forgets the password (unless you keep it for older firmware below).") }, &["dim-label"]);
    intro.set_margin_start(20);
    intro.set_margin_end(20);
    intro.set_margin_top(14);
    intro.set_margin_bottom(10);
    body.append(&intro);
    let fields = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list", "group-body"]).build();
    let email = adw::EntryRow::builder().title(t("Email")).input_purpose(gtk::InputPurpose::Email).build();
    crate::ui::hint::fits(&email);
    let password = adw::PasswordEntryRow::builder().title(t("Password")).build();
    crate::ui::hint::fits(&password);
    fields.append(&email);
    fields.append(&password);
    body.append(&fields);
    // The one case where the password itself is kept: older firmware's login version 1 sends it.
    let g = Group::new(None).with_footer(t("Some plugs and bulbs on older firmware (the securePassthrough protocol, login version 1) check your password itself, not a hash. Only for those can TapoCtrl keep the password, encrypted with a key in the phone's keyring like the hashes. Leave this off unless TapoCtrl tells you a device needs it."));
    let keep = adw::SwitchRow::builder().title(t("Keep the password for older firmware")).subtitle(t("Off unless a device needs it")).build();
    g.add(&keep);
    body.append(&g.root);
    let foot = gtk::Box::new(gtk::Orientation::Vertical, 12);
    foot.set_margin_start(20);
    foot.set_margin_end(20);
    foot.set_margin_top(12);
    let save = widgets::cta(t("Save"), None, |_| {});
    save.set_sensitive(false);
    foot.append(&save);
    foot.append(&widgets::text(t("TapoCtrl never sends your email or password anywhere: not to TP-Link, not to any server. Only your own devices on this network see them, inside their encrypted login: a hash of them, or for older firmware that asks for it, the password itself."), &["dim-label", "caption"]));
    body.append(&foot);
    let check: Rc<dyn Fn()> = {
        let (email, password, save) = (email.clone(), password.clone(), save.clone());
        Rc::new(move || save.set_sensitive(email.text().contains('@') && !password.text().is_empty()))
    };
    let c2 = check.clone();
    email.connect_changed(move |_| c2());
    let c3 = check.clone();
    password.connect_changed(move |_| c3());
    {
        let (w, page, email, password, keep) = (win.clone(), page.clone(), email.clone(), password.clone(), keep.clone());
        save.connect_clicked(move |b| {
            let e: String = email.text().chars().take(254).collect();
            let p: String = password.text().chars().take(128).collect();
            let k = keep.is_active();
            b.set_sensitive(false);
            crate::data::guard::ask_again();
            let (w, page, b, email, password) = (w.clone(), page.clone(), b.clone(), email.clone(), password.clone());
            rt::spawn_local(async move {
                let ok = devices::blocking(move || account::save(&e, &p, k)).await;
                b.set_sensitive(true);
                if ok {
                    email.set_text("");
                    password.set_text("");
                    devices::reset_sessions();
                    rt::spawn_local(devices::refresh_all());
                    w.toast(t("Account saved"));
                    w.close_page(&page);
                } else {
                    w.toast(t("Couldn't save the account. Try again."));
                }
            });
        });
    }
    win.push(&page);
}

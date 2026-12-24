//! `poulailler`: watch the henhouse camera, a Tapo battery camera, from the desktop.

mod decoder;
mod i18n;
mod player;
mod recording;
mod secret;
mod settings;
mod sound;
mod window;

use adw::prelude::*;

const APPLICATION_ID: &str = "be.valuya.Poulailler";

fn main() -> gtk::glib::ExitCode {
    let application = adw::Application::builder()
        .application_id(APPLICATION_ID)
        .build();
    application.connect_startup(|_| load_style());
    application.connect_activate(|application| match application.active_window() {
        Some(window) => window.present(),
        None => window::present(application),
    });
    application.run()
}

fn load_style() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

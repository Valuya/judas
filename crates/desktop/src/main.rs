//! `judas`: watch a Tapo camera from the desktop.

mod country;
mod decoder;
mod events;
mod headless;
mod i18n;
mod journal;
mod journal_view;
mod player;
mod recording;
mod secret;
mod settings;
mod sound;
mod window;

use adw::prelude::*;
use gtk::gio;
use gtk::glib::ExitCode;

const APPLICATION_ID: &str = "be.valuya.Judas";

const USAGE: &str = "usage: judas [option]

Without an option, the window opens on the camera.

  --journal                show the journal, the camera stays closed
  --events                 print and write down each new movement, the camera stays closed
  --look                   keep a picture and 5 seconds of sound in the journal, then close the camera
  --note <text> [<entry>]  write a note in the journal, or on one of its entries
  --battery                print what is left in the battery";

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    let done = match arguments[..] {
        [] => return run(window::present, gio::ApplicationFlags::empty()),
        // Beside a window that may already be open on the camera.
        ["--journal"] => {
            return run(journal_view::show_alone, gio::ApplicationFlags::NON_UNIQUE);
        }
        ["--events"] => events::print(),
        ["--look"] => headless::look(),
        ["--note", text] => headless::note(text, None),
        ["--note", text, entry] => headless::note(text, Some(entry)),
        ["--battery"] => headless::battery(),
        _ => Err(USAGE.into()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(present: fn(&adw::Application), flags: gio::ApplicationFlags) -> ExitCode {
    let application = adw::Application::builder()
        .application_id(APPLICATION_ID)
        .flags(flags)
        .build();
    application.connect_startup(|_| load_style());
    application.connect_activate(move |application| match application.active_window() {
        Some(window) => window.present(),
        None => present(application),
    });
    application.run_with_args::<&str>(&[])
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

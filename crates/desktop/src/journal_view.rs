//! The journal on screen: a search, then its results one page at a time.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib};

use crate::events::now;
use crate::i18n::tr;
use crate::journal::{Entry, Journal, Kind, Page, Search, existing};

const PAGE_SIZE: usize = 20;
const THUMBNAIL: (i32, i32) = (112, 63);
const DAY: i64 = 24 * 3600 * 1000;
/// What can be asked for, and the kinds it stands for.
const KINDS: [(&str, &[Kind]); 4] = [
    ("Everything", &[]),
    ("Movements", Kind::MOVEMENTS),
    ("Looks", &[Kind::Look]),
    ("Notes", &[Kind::Note]),
];
/// Periods, in days up to now.
const PERIODS: [(&str, Option<i64>); 4] = [
    ("Any date", None),
    ("Last 24 hours", Some(1)),
    ("Last 7 days", Some(7)),
    ("Last 30 days", Some(30)),
];

struct View {
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    pages: gtk::Stack,
    label: gtk::Label,
    newer: gtk::Button,
    older: gtk::Button,
    text: gtk::SearchEntry,
    kind: gtk::DropDown,
    period: gtk::DropDown,
    journal: Option<Journal>,
    number: Cell<usize>,
}

/// Shows the journal over `parent`.
pub fn show_over(parent: &impl IsA<gtk::Widget>) {
    adw::Dialog::builder()
        .title(tr("Journal"))
        .content_width(560)
        .content_height(560)
        .child(&content())
        .build()
        .present(Some(parent));
}

/// Shows the journal alone: the camera stays closed.
pub fn show_alone(application: &adw::Application) {
    adw::ApplicationWindow::builder()
        .application(application)
        .title(tr("Journal"))
        .default_width(620)
        .default_height(680)
        .content(&content())
        .build()
        .present();
}

fn content() -> adw::ToolbarView {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .valign(gtk::Align::Start)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&list)
        .build();
    let empty = adw::StatusPage::builder()
        .icon_name("document-open-recent-symbolic")
        .title(tr("Nothing found"))
        .build();
    let pages = gtk::Stack::new();
    pages.add_named(&empty, Some("empty"));
    pages.add_named(&scroll, Some("list"));

    let label = gtk::Label::new(None);
    let newer = button("go-previous-symbolic", tr("Newer"));
    let older = button("go-next-symbolic", tr("Older"));
    let bottom = gtk::CenterBox::builder()
        .start_widget(&newer)
        .center_widget(&label)
        .end_widget(&older)
        .css_classes(["toolbar"])
        .build();
    let text = gtk::SearchEntry::builder()
        .placeholder_text(tr("Search"))
        .hexpand(true)
        .build();
    let kind = choice(KINDS.map(|(name, _)| tr(name)));
    let period = choice(PERIODS.map(|(name, _)| tr(name)));
    let search = gtk::Box::builder()
        .spacing(6)
        .css_classes(["toolbar"])
        .build();
    search.append(&text);
    search.append(&kind);
    search.append(&period);
    let header = adw::HeaderBar::new();
    let refresh = button("view-refresh-symbolic", tr("Refresh"));
    header.pack_start(&refresh);

    let view = Rc::new(View {
        list,
        scroll,
        pages: pages.clone(),
        label,
        newer,
        older,
        text,
        kind,
        period,
        journal: Journal::open()
            .inspect_err(|error| eprintln!("journal: {error}"))
            .ok(),
        number: Cell::default(),
    });
    let this = view.clone();
    view.newer
        .connect_clicked(move |_| this.show(this.number.get().saturating_sub(1)));
    let this = view.clone();
    view.older
        .connect_clicked(move |_| this.show(this.number.get() + 1));
    let this = view.clone();
    refresh.connect_clicked(move |_| this.show(0));
    let this = view.clone();
    view.text.connect_search_changed(move |_| this.show(0));
    for choice in [&view.kind, &view.period] {
        let this = view.clone();
        choice.connect_selected_notify(move |_| this.show(0));
    }
    view.show(0);

    let content = adw::ToolbarView::builder().content(&pages).build();
    content.add_top_bar(&header);
    content.add_top_bar(&search);
    content.add_bottom_bar(&bottom);
    content
}

impl View {
    fn search(&self) -> Search {
        let kind = KINDS.get(self.kind.selected() as usize);
        let days = PERIODS
            .get(self.period.selected() as usize)
            .and_then(|(_, days)| *days);
        Search {
            text: self.text.text().into(),
            kinds: kind.map_or(&[], |(_, kinds)| kinds),
            since: days.map_or(0, |days| now() - days * DAY),
        }
    }

    fn show(&self, number: usize) {
        let Some(journal) = &self.journal else { return };
        match journal.page(&self.search(), number, PAGE_SIZE) {
            Ok(page) => self.show_page(&page),
            Err(error) => eprintln!("journal: {error}"),
        }
    }

    fn show_page(&self, page: &Page) {
        self.number.set(page.number);
        self.list.remove_all();
        for entry in &page.entries {
            self.list.append(&row(entry));
        }
        self.scroll.vadjustment().set_value(0.0);
        self.pages
            .set_visible_child_name(if page.total == 0 { "empty" } else { "list" });
        self.label.set_label(&format!(
            "{} / {} ({})",
            page.number + 1,
            page.count,
            page.total
        ));
        self.newer.set_sensitive(page.number > 0);
        self.older.set_sensitive(page.number + 1 < page.count);
    }
}

fn row(entry: &Entry) -> adw::ActionRow {
    let time = glib::DateTime::from_unix_local(entry.time / 1000)
        .and_then(|time| time.format("%a %-d %b, %H:%M:%S"))
        .unwrap_or_default();
    let mut details = vec![time.to_string()];
    if !entry.text.is_empty() {
        details.push(entry.kind.name().to_owned());
    }
    if let Some(battery) = entry.battery {
        details.push(format!("{} {battery} %", tr("battery")));
    }
    let title = if entry.text.is_empty() {
        entry.kind.name()
    } else {
        &entry.text
    };
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(details.join(" · "))
        .build();
    if let Some(picture) = existing(entry.picture.as_ref())
        && let Some(thumbnail) = thumbnail(picture)
    {
        row.add_prefix(&thumbnail);
        row.set_activatable(true);
        let file = gio::File::for_path(picture);
        row.connect_activated(move |_| open(&file));
    }
    if let Some(sound) = existing(entry.sound.as_ref()) {
        let listen = button("media-playback-start-symbolic", tr("Listen"));
        listen.set_valign(gtk::Align::Center);
        listen.add_css_class("flat");
        let file = gio::File::for_path(sound);
        listen.connect_clicked(move |_| open(&file));
        row.add_suffix(&listen);
    }
    row
}

/// Opens a file in the application the user chose for it.
fn open(file: &gio::File) {
    gtk::FileLauncher::new(Some(file)).launch(
        gtk::Window::NONE,
        gio::Cancellable::NONE,
        |result| {
            if let Err(error) = result {
                eprintln!("journal: {error}");
            }
        },
    );
}

fn choice(names: [&str; 4]) -> gtk::DropDown {
    gtk::DropDown::from_strings(&names)
}

/// The picture in small, unless its file cannot be read.
fn thumbnail(path: &Path) -> Option<gtk::Picture> {
    let (width, height) = THUMBNAIL;
    // Twice the size, for dense screens.
    let pixels = gdk_pixbuf::Pixbuf::from_file_at_scale(path, width * 2, height * 2, true).ok()?;
    Some(
        gtk::Picture::builder()
            .paintable(&gdk::Texture::for_pixbuf(&pixels))
            .width_request(width)
            .height_request(height)
            .can_shrink(true)
            .margin_top(6)
            .margin_bottom(6)
            .build(),
    )
}

fn button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .build()
}

#[cfg(test)]
pub fn choices() -> impl Iterator<Item = &'static str> {
    let kinds = KINDS.into_iter().map(|(name, _)| name);
    kinds.chain(PERIODS.into_iter().map(|(name, _)| name))
}

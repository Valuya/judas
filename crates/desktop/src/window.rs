//! The window: sign-in, waiting and live view, one at a time.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use tapo_stream::{AccountSecret, Login, Resolution};

use crate::i18n::tr;
use crate::player::{Event, Failure, Outputs, Player, Request, parse_address};
use crate::recording::{Recording, new_file};
use crate::secret;
use crate::settings::Settings;

const SIGN_IN_PAGE: &str = "sign-in";
const STATUS_PAGE: &str = "status";
const VIDEO_PAGE: &str = "video";
const BATTERY_LIMIT: Duration = Duration::from_secs(5 * 60);
/// Long enough to read the toast and press its button.
const TOAST_SECONDS: u32 = 6;

struct Window {
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    bars: adw::ToolbarView,
    pages: gtk::Stack,
    sign_in: SignInPage,
    status: StatusPage,
    video: gtk::Picture,
    elapsed: gtk::Label,
    controls: Controls,
    settings: RefCell<Settings>,
    account: RefCell<Option<AccountSecret>>,
    /// Whether `account` still has to prove itself before going to the keyring.
    is_new_account: Cell<bool>,
    player: RefCell<Option<Player>>,
    /// Tells the messages of the current live view from those of an earlier one.
    generation: Cell<u32>,
    playing_since: Cell<Option<Instant>>,
    recording_since: Cell<Option<Instant>>,
}

struct SignInPage {
    page: adw::StatusPage,
    password: adw::PasswordEntryRow,
    address: adw::EntryRow,
    button: gtk::Button,
}

struct StatusPage {
    page: adw::StatusPage,
    spinner: adw::Spinner,
    button: gtk::Button,
}

struct Controls {
    pause: gtk::Button,
    sound: gtk::ToggleButton,
    high_definition: gtk::ToggleButton,
    picture: gtk::Button,
    record: gtk::ToggleButton,
    full_screen: gtk::Button,
}

pub fn present(application: &adw::Application) {
    let window = Rc::new(Window::new(application));
    window.connect_controls();
    window.add_actions(application);
    window.window.present();
    glib::spawn_future_local(async move {
        match gio::spawn_blocking(secret::load).await {
            Ok(Ok(Some(account))) => {
                window.account.replace(Some(account));
                window.watch();
            }
            Ok(Ok(None)) => window.ask_for_password(None),
            _ => {
                window.notify(tr("The keyring is not available"));
                window.ask_for_password(None);
            }
        }
    });
}

impl Window {
    fn new(application: &adw::Application) -> Self {
        let settings = Settings::load();
        let sign_in = SignInPage::new();
        let status = StatusPage::new();
        let controls = Controls::new(&settings);
        let video = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .css_classes(["video"])
            .build();
        let elapsed = gtk::Label::builder()
            .css_classes(["elapsed"])
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .margin_start(12)
            .margin_top(12)
            .visible(false)
            .build();
        let screen = gtk::Overlay::builder().child(&video).build();
        screen.add_overlay(&elapsed);

        let pages = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        pages.add_named(&status.page, Some(STATUS_PAGE));
        pages.add_named(&sign_in.page, Some(SIGN_IN_PAGE));
        pages.add_named(&screen, Some(VIDEO_PAGE));

        let bars = adw::ToolbarView::builder().content(&pages).build();
        bars.add_top_bar(&controls.header());
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&bars));
        let window = adw::ApplicationWindow::builder()
            .application(application)
            .title(tr("Henhouse"))
            .default_width(1024)
            .default_height(640)
            .width_request(420)
            .height_request(320)
            .content(&toasts)
            .build();
        Self {
            window,
            toasts,
            bars,
            pages,
            sign_in,
            status,
            video,
            elapsed,
            controls,
            settings: RefCell::new(settings),
            account: RefCell::default(),
            is_new_account: Cell::default(),
            player: RefCell::default(),
            generation: Cell::default(),
            playing_since: Cell::default(),
            recording_since: Cell::default(),
        }
    }

    fn connect_controls(self: &Rc<Self>) {
        let this = self.clone();
        self.sign_in.button.connect_clicked(move |_| this.sign_in());
        let this = self.clone();
        self.sign_in
            .password
            .connect_entry_activated(move |_| this.sign_in());
        let this = self.clone();
        self.status.button.connect_clicked(move |_| this.watch());

        let controls = &self.controls;
        let this = self.clone();
        controls
            .pause
            .connect_clicked(move |_| this.pause(tr("Paused")));
        let this = self.clone();
        controls.sound.connect_toggled(move |button| {
            let muted = !button.is_active();
            show_sound(button);
            if let Some(player) = &*this.player.borrow() {
                player.set_muted(muted);
            }
            this.change_settings(|settings| settings.muted = muted);
        });
        let this = self.clone();
        controls.high_definition.connect_toggled(move |button| {
            let is_active = button.is_active();
            this.change_settings(|settings| settings.high_definition = is_active);
            this.watch();
        });
        let this = self.clone();
        controls
            .picture
            .connect_clicked(move |_| this.take_picture());
        let this = self.clone();
        controls.record.connect_toggled(move |button| {
            if button.is_active() {
                this.start_recording();
            } else {
                this.finish_recording();
            }
        });
        let this = self.clone();
        controls
            .full_screen
            .connect_clicked(move |_| this.window.fullscreen());

        let this = self.clone();
        self.window.connect_fullscreened_notify(move |window| {
            this.bars.set_reveal_top_bars(!window.is_fullscreen());
        });
        let double_click = gtk::GestureClick::new();
        let this = self.clone();
        double_click.connect_pressed(move |_, presses, _, _| {
            if presses == 2 {
                this.window.set_fullscreened(!this.window.is_fullscreen());
            }
        });
        self.video.add_controller(double_click);

        // The live view would otherwise keep the camera awake without a window.
        let this = self.clone();
        self.window.connect_close_request(move |_| {
            this.finish_recording_now();
            this.stop();
            glib::Propagation::Proceed
        });
        let this = self.clone();
        glib::timeout_add_seconds_local(1, move || {
            this.tick();
            glib::ControlFlow::Continue
        });
    }

    fn add_actions(self: &Rc<Self>, application: &adw::Application) {
        let this = self.clone();
        let full_screen = gio::ActionEntry::builder("full-screen")
            .activate(move |window: &adw::ApplicationWindow, _, _| {
                window.set_fullscreened(!window.is_fullscreen());
            })
            .build();
        let leave = gio::ActionEntry::builder("leave-full-screen")
            .activate(|window: &adw::ApplicationWindow, _, _| window.unfullscreen())
            .build();
        let sign_in = gio::ActionEntry::builder("sign-in")
            .activate(move |_, _, _| {
                this.stop();
                this.ask_for_password(None);
            })
            .build();
        let this = self.clone();
        let saves_battery = gio::ActionEntry::builder("saves-battery")
            .state(self.settings.borrow().saves_battery.to_variant())
            .change_state(move |_, action, state| {
                let Some(state) = state else { return };
                action.set_state(state);
                let enabled = state.get().unwrap_or(true);
                this.change_settings(|settings| settings.saves_battery = enabled);
            })
            .build();
        self.window
            .add_action_entries([full_screen, leave, sign_in, saves_battery]);
        application.set_accels_for_action("win.full-screen", &["F11"]);
        application.set_accels_for_action("win.leave-full-screen", &["Escape"]);
        application.set_accels_for_action("window.close", &["<Control>q", "<Control>w"]);
    }

    fn ask_for_password(&self, problem: Option<(&str, &str)>) {
        let (title, description) = problem.unwrap_or((
            tr("Sign in to the camera"),
            tr("Use the password of your TP-Link account, the one of the Tapo app. Only its fingerprint is kept, in the system keyring."),
        ));
        self.sign_in.page.set_title(title);
        self.sign_in.page.set_description(Some(description));
        self.show_page(SIGN_IN_PAGE);
        self.sign_in.password.grab_focus();
    }

    fn sign_in(self: &Rc<Self>) {
        let address = self.sign_in.address.text();
        if !address.trim().is_empty() {
            let Some(address) = parse_address(&address) else {
                self.notify(tr("This is not a network address"));
                return;
            };
            self.change_settings(|settings| settings.address = Some(address));
        }
        let password = self.sign_in.password.text();
        if !password.is_empty() {
            self.account
                .replace(Some(AccountSecret::from_password(&password)));
            self.is_new_account.set(true);
        }
        if self.account.borrow().is_some() {
            self.watch();
        }
    }

    fn watch(self: &Rc<Self>) {
        let Some(account) = self.account.borrow().clone() else {
            return;
        };
        self.stop();
        self.status.show_waiting(tr("Looking for the camera…"));
        self.show_page(STATUS_PAGE);
        let settings = self.settings.borrow().clone();
        let (player, outputs) = Player::start(Request {
            address: settings.address,
            login: Login::Account(account),
            resolution: if settings.high_definition {
                Resolution::High
            } else {
                Resolution::Low
            },
            muted: settings.muted,
        });
        self.player.replace(Some(player));
        self.listen(outputs);
    }

    fn listen(self: &Rc<Self>, outputs: Outputs) {
        let generation = self.generation.get();
        let this = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(event) = outputs.events.recv().await {
                this.handle(event, this.generation.get() == generation);
            }
        });
        let this = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(frame) = outputs.frames.recv().await {
                if this.generation.get() != generation {
                    break;
                }
                this.show_frame(&frame);
            }
        });
    }

    fn handle(self: &Rc<Self>, event: Event, is_current: bool) {
        match event {
            // A recording outlives the live view it comes from.
            Event::RecordingSaved(path) => self.offer_file(tr("Video saved"), path),
            Event::RecordingFailed(reason) => {
                self.controls.record.set_active(false);
                self.notify_failure(&reason);
            }
            _ if !is_current => {}
            Event::Searching => {
                self.status.show_waiting(tr("Looking for the camera…"));
                self.show_page(STATUS_PAGE);
            }
            Event::Connected(address) => {
                self.status.show_waiting(tr("Waiting for the picture…"));
                self.change_settings(|settings| settings.address = Some(address));
                self.keep_account();
            }
            Event::Ended(failure) => {
                self.stop();
                self.show_failure(failure);
            }
        }
    }

    fn show_failure(&self, failure: Option<Failure>) {
        match failure {
            None => self.status.show_stopped(tr("Paused"), ""),
            Some(Failure::NotFound) => self.status.show_stopped(
                tr("The camera sleeps"),
                tr("It did not answer on this network. Opening it once in the Tapo app wakes it up."),
            ),
            Some(Failure::Other(reason)) => {
                self.status.show_stopped(tr("The live view stopped"), &reason);
            }
            Some(Failure::Rejected) => {
                self.ask_for_password(Some((
                    tr("The camera refused this password"),
                    tr("Check the password. If it is right, turn on “Third-Party Compatibility” in the Tapo app: Me, Third-Party Services."),
                )));
                return;
            }
        }
        self.show_page(STATUS_PAGE);
    }

    fn show_frame(&self, frame: &gdk::MemoryTexture) {
        self.video.set_paintable(Some(frame));
        if self.playing_since.get().is_none() {
            self.playing_since.set(Some(Instant::now()));
        }
        self.show_page(VIDEO_PAGE);
    }

    /// Stores an account the camera has just accepted.
    fn keep_account(self: &Rc<Self>) {
        if !self.is_new_account.replace(false) {
            return;
        }
        self.sign_in.password.set_text("");
        let Some(account) = self.account.borrow().clone() else {
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            if !matches!(
                gio::spawn_blocking(move || secret::store(&account)).await,
                Ok(Ok(()))
            ) {
                this.notify(tr("The keyring is not available"));
            }
        });
    }

    fn pause(&self, title: &str) {
        self.controls.record.set_active(false);
        self.stop();
        self.status
            .show_stopped(title, tr("The camera saves its battery meanwhile."));
        self.show_page(STATUS_PAGE);
    }

    fn stop(&self) {
        self.controls.record.set_active(false);
        self.generation.set(self.generation.get() + 1);
        self.player.replace(None);
        self.playing_since.set(None);
        self.video.set_paintable(gdk::Paintable::NONE);
    }

    fn show_page(&self, page: &str) {
        self.pages.set_visible_child_name(page);
        self.controls.set_playing(page == VIDEO_PAGE);
    }

    fn tick(&self) {
        let is_recording = self.recording_since.get();
        self.elapsed.set_visible(is_recording.is_some());
        if let Some(since) = is_recording {
            let seconds = since.elapsed().as_secs();
            self.elapsed
                .set_label(&format!("● {:02}:{:02}", seconds / 60, seconds % 60));
        } else if self.settings.borrow().saves_battery
            && self
                .playing_since
                .get()
                .is_some_and(|since| since.elapsed() >= BATTERY_LIMIT)
        {
            self.pause(tr("Paused after 5 minutes"));
        }
    }

    fn take_picture(&self) {
        let Some(frame) = self.video.paintable().and_downcast::<gdk::Texture>() else {
            return;
        };
        let saved = new_file(glib::UserDirectory::Pictures, "png")
            .map_err(|error| error.to_string())
            .and_then(|path| {
                frame
                    .save_to_png(&path)
                    .map_err(|error| error.to_string())?;
                Ok(path)
            });
        match saved {
            Ok(path) => self.offer_file(tr("Picture saved"), path),
            Err(reason) => self.notify_failure(&reason),
        }
    }

    fn start_recording(&self) {
        let started = self.player.borrow().as_ref().map(Player::start_recording);
        match started {
            Some(Ok(())) => self.recording_since.set(Some(Instant::now())),
            Some(Err(error)) => {
                self.controls.record.set_active(false);
                self.notify_failure(&error.to_string());
            }
            None => self.controls.record.set_active(false),
        }
    }

    fn take_recording(&self) -> Option<Recording> {
        self.recording_since.set(None);
        self.elapsed.set_visible(false);
        self.player
            .borrow()
            .as_ref()
            .and_then(Player::take_recording)
    }

    fn finish_recording(self: &Rc<Self>) {
        let Some(recording) = self.take_recording() else {
            return;
        };
        self.notify(tr("Saving the video…"));
        let this = self.clone();
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || recording.finish()).await {
                Ok(Ok(path)) => this.offer_file(tr("Video saved"), path),
                Ok(Err(error)) => this.notify_failure(&error.to_string()),
                Err(_) => this.notify_failure(""),
            }
        });
    }

    /// Finishes before the application leaves: nothing would be left to do it later.
    fn finish_recording_now(&self) {
        if let Some(Err(error)) = self.take_recording().map(Recording::finish) {
            eprintln!("{}: {error}", tr("Could not save"));
        }
    }

    fn change_settings(&self, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.settings.borrow_mut();
        change(&mut settings);
        if let Err(error) = settings.save() {
            eprintln!("{}: {error}", tr("Could not save"));
        }
    }

    fn offer_file(&self, title: &str, path: PathBuf) {
        let toast = adw::Toast::builder()
            .title(title)
            .button_label(tr("Open"))
            .timeout(TOAST_SECONDS)
            .build();
        let window = self.window.clone();
        toast.connect_button_clicked(move |_| open_file(&window, &path));
        self.show_toast(toast);
    }

    /// The latest news replaces the previous one instead of waiting behind it.
    fn show_toast(&self, toast: adw::Toast) {
        self.toasts.dismiss_all();
        self.toasts.add_toast(toast);
    }

    fn notify(&self, title: &str) {
        self.show_toast(adw::Toast::new(&glib::markup_escape_text(title)));
    }

    fn notify_failure(&self, reason: &str) {
        self.notify(&format!("{} {reason}", tr("Could not save")));
    }
}

fn open_file(window: &adw::ApplicationWindow, path: &Path) {
    gtk::FileLauncher::new(Some(&gio::File::for_path(path))).launch(
        Some(window),
        gio::Cancellable::NONE,
        |result| {
            if let Err(error) = result {
                eprintln!("{error}");
            }
        },
    );
}

impl SignInPage {
    fn new() -> Self {
        let password = adw::PasswordEntryRow::builder()
            .title(tr("TP-Link account password"))
            .build();
        let address = adw::EntryRow::builder()
            .title(tr("Camera address (optional)"))
            .build();
        let fields = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        fields.append(&password);
        fields.append(&address);
        let button = pill_button(tr("Watch"));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
        content.append(&fields);
        content.append(&button);
        let clamp = adw::Clamp::builder()
            .maximum_size(420)
            .child(&content)
            .build();
        let page = adw::StatusPage::builder()
            .icon_name("camera-video-symbolic")
            .child(&clamp)
            .build();
        Self {
            page,
            password,
            address,
            button,
        }
    }
}

impl StatusPage {
    fn new() -> Self {
        let spinner = adw::Spinner::builder().height_request(48).build();
        let button = pill_button(tr("Watch"));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&spinner);
        content.append(&button);
        let page = adw::StatusPage::builder().child(&content).build();
        let this = Self {
            page,
            spinner,
            button,
        };
        this.show_waiting(tr("Looking for the camera…"));
        this
    }

    fn show_waiting(&self, title: &str) {
        self.show(title, tr("It can take a moment to wake up."), true);
    }

    fn show_stopped(&self, title: &str, description: &str) {
        self.show(title, description, false);
    }

    fn show(&self, title: &str, description: &str, is_waiting: bool) {
        self.page.set_title(title);
        self.page
            .set_description(Some(&glib::markup_escape_text(description)));
        self.page
            .set_icon_name((!is_waiting).then_some("camera-video-symbolic"));
        self.spinner.set_visible(is_waiting);
        self.button.set_visible(!is_waiting);
    }
}

impl Controls {
    fn new(settings: &Settings) -> Self {
        let sound = gtk::ToggleButton::builder()
            .active(!settings.muted)
            .tooltip_text(tr("Sound"))
            .build();
        show_sound(&sound);
        Self {
            pause: icon_button("media-playback-pause-symbolic", tr("Pause")),
            sound,
            high_definition: gtk::ToggleButton::builder()
                .label("HD")
                .active(settings.high_definition)
                .tooltip_text(tr("High definition"))
                .build(),
            picture: icon_button("camera-photo-symbolic", tr("Take a picture")),
            record: gtk::ToggleButton::builder()
                .icon_name("media-record-symbolic")
                .tooltip_text(tr("Record"))
                .css_classes(["recording"])
                .build(),
            full_screen: icon_button("view-fullscreen-symbolic", tr("Full screen")),
        }
    }

    fn header(&self) -> adw::HeaderBar {
        let menu = gio::Menu::new();
        menu.append(
            Some(tr("Pause after 5 minutes to save the battery")),
            Some("win.saves-battery"),
        );
        menu.append(Some(tr("Change password or address")), Some("win.sign-in"));
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .tooltip_text(tr("Menu"))
            .primary(true)
            .build();
        let header = adw::HeaderBar::new();
        header.pack_start(&self.pause);
        header.pack_start(&self.sound);
        header.pack_start(&self.high_definition);
        header.pack_end(&menu_button);
        header.pack_end(&self.full_screen);
        header.pack_end(&self.record);
        header.pack_end(&self.picture);
        header
    }

    fn set_playing(&self, is_playing: bool) {
        self.pause.set_sensitive(is_playing);
        self.high_definition.set_sensitive(is_playing);
        self.picture.set_sensitive(is_playing);
        self.record.set_sensitive(is_playing);
    }
}

fn show_sound(button: &gtk::ToggleButton) {
    button.set_icon_name(if button.is_active() {
        "audio-volume-high-symbolic"
    } else {
        "audio-volume-muted-symbolic"
    });
}

fn icon_button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .build()
}

fn pill_button(label: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(label)
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build()
}

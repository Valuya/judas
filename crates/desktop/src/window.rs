//! The window: sign-in, waiting and live view, one at a time.

use std::cell::{Cell, RefCell};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use tapo_stream::cloud::{Account, Cloud, CloudError, CodeSource, Movement, PendingSignIn, SignIn};
use tapo_stream::{AccountSecret, Login, Proof, Resolution};

use crate::country;
use crate::events;
use crate::i18n::tr;
use crate::journal::Kind;
use crate::journal_view;
use crate::player::{Event, Failure, Outputs, Player, Request, parse_address};
use crate::recording::{Recording, new_file};
use crate::secret;
use crate::settings::{self, Settings};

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
    /// Whether `account` comes from TP-Link's cloud rather than from the password alone.
    is_from_cloud: Cell<bool>,
    /// A cloud sign-in waiting for its code.
    pending: RefCell<Option<Box<Pending>>>,
    player: RefCell<Option<Player>>,
    /// Tells the messages of the current live view from those of an earlier one.
    generation: Cell<u32>,
    /// Tells the current reader of events from an earlier one.
    events_generation: Cell<u32>,
    playing_since: Cell<Option<Instant>>,
    recording_since: Cell<Option<Instant>>,
}

struct Pending {
    cloud: Cloud,
    sign_in: PendingSignIn,
    password: String,
}

enum CloudAnswer {
    SignedIn(Box<SignedIn>),
    CodeNeeded(Box<Pending>),
}

struct SignedIn {
    secret: AccountSecret,
    cloud: Cloud,
    account: Account,
}

struct SignInPage {
    page: adw::StatusPage,
    email: adw::EntryRow,
    code: adw::EntryRow,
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
    window.resume_events();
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
            .title("Judas")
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
            is_from_cloud: Cell::default(),
            pending: RefCell::default(),
            player: RefCell::default(),
            generation: Cell::default(),
            events_generation: Cell::default(),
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
        for row in [&self.sign_in.email, &self.sign_in.code] {
            let this = self.clone();
            row.connect_entry_activated(move |_| this.sign_in());
        }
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
        let journal = gio::ActionEntry::builder("journal")
            .activate(|window: &adw::ApplicationWindow, _, _| journal_view::show_over(window))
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
            .add_action_entries([full_screen, leave, sign_in, journal, saves_battery]);
        application.set_accels_for_action("win.journal", &["<Control>j"]);
        application.set_accels_for_action("win.full-screen", &["F11"]);
        application.set_accels_for_action("win.leave-full-screen", &["Escape"]);
        application.set_accels_for_action("window.close", &["<Control>q", "<Control>w"]);
    }

    fn ask_for_password(&self, problem: Option<(&str, &str)>) {
        let (title, description) = problem.unwrap_or((
            tr("Sign in to the camera"),
            tr("Use the email address and password of your Tapo app. The password itself is not kept: only its fingerprints and the TP-Link session are, in the system keyring."),
        ));
        self.sign_in.page.set_title(title);
        self.sign_in.page.set_description(Some(description));
        self.pending.replace(None);
        self.sign_in.ask_for_code(false);
        self.show_page(SIGN_IN_PAGE);
        self.sign_in.email.grab_focus();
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
        if let Some(pending) = self.pending.take() {
            let code = self.sign_in.code.text().trim().to_owned();
            if code.is_empty() {
                self.pending.replace(Some(pending));
            } else {
                self.ask_cloud(move || confirm(*pending, &code));
            }
            return;
        }
        let email = self.sign_in.email.text().trim().to_owned();
        let password = self.sign_in.password.text().to_string();
        if !email.is_empty() && !is_email(&email) {
            self.notify(tr("This is not an email address"));
            return;
        }
        if !email.is_empty() && !password.is_empty() {
            let Some(keys) = settings::app_keys() else {
                let path = settings::app_keys_path();
                self.notify(&format!("{} {}", tr("Missing file:"), path.display()));
                return;
            };
            let cloud = Cloud::new(keys, self.terminal(), country::current());
            self.ask_cloud(move || sign_in(cloud, &email, password));
            return;
        }
        // Without an email address, the password alone goes straight to the camera.
        if !password.is_empty() {
            self.account
                .replace(Some(AccountSecret::from_password(&password)));
            self.is_new_account.set(true);
            self.is_from_cloud.set(false);
        }
        if self.account.borrow().is_some() {
            self.watch();
        }
    }

    /// Goes on with the session of an earlier run.
    fn resume_events(self: &Rc<Self>) {
        let Some(keys) = settings::app_keys() else {
            return;
        };
        let this = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(Ok(Some(account))) = gio::spawn_blocking(secret::load_session).await {
                let cloud = Cloud::new(keys, this.terminal(), country::current());
                this.follow_events(cloud, account);
            }
        });
    }

    fn keep_session(self: &Rc<Self>, cloud: Cloud, account: Account) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            let stored = gio::spawn_blocking(move || {
                let stored = secret::store_session(&account);
                (account, stored)
            });
            let Ok((account, stored)) = stored.await else {
                return;
            };
            if stored.is_err() {
                this.notify(tr("The keyring is not available"));
            }
            this.follow_events(cloud, account);
        });
    }

    fn follow_events(self: &Rc<Self>, cloud: Cloud, account: Account) {
        let generation = self.events_generation.get() + 1;
        self.events_generation.set(generation);
        let this = self.clone();
        glib::spawn_future_local(events::follow(cloud, account, move |news| {
            if this.events_generation.get() != generation {
                return ControlFlow::Break(());
            }
            match news {
                Ok(movement) => this.show_movement(&movement),
                Err(CloudError::Expired) => {
                    this.notify(tr(
                        "Sign in with your email address again to receive the camera's events",
                    ));
                    return ControlFlow::Break(());
                }
                // The network may come back.
                Err(error) => eprintln!("events: {error}"),
            }
            ControlFlow::Continue(())
        }));
    }

    fn show_movement(&self, movement: &Movement) {
        let what = Kind::from(movement.kind).name();
        let time = glib::DateTime::from_unix_local(movement.time / 1000)
            .and_then(|time| time.format("%H:%M"))
            .unwrap_or_default();
        eprintln!("event: {:?} at {time}, {}", movement.kind, movement.title);
        self.notify(&format!("{what}, {time}"));
    }

    fn terminal(&self) -> String {
        let known = self.settings.borrow().terminal.clone();
        known.unwrap_or_else(|| {
            let terminal = Cloud::new_terminal();
            self.change_settings(|settings| settings.terminal = Some(terminal.clone()));
            terminal
        })
    }

    fn ask_cloud(
        self: &Rc<Self>,
        request: impl FnOnce() -> Result<CloudAnswer, CloudError> + Send + 'static,
    ) {
        self.stop();
        self.status.show(tr("Signing in to TP-Link…"), "", true);
        self.show_page(STATUS_PAGE);
        let generation = self.generation.get();
        let this = self.clone();
        glib::spawn_future_local(async move {
            let answer = gio::spawn_blocking(request).await;
            if this.generation.get() != generation {
                return;
            }
            match answer {
                Ok(Ok(CloudAnswer::SignedIn(signed_in))) => {
                    let SignedIn {
                        secret,
                        cloud,
                        account,
                    } = *signed_in;
                    this.account.replace(Some(secret));
                    this.keep_session(cloud, account);
                    this.is_new_account.set(true);
                    this.is_from_cloud.set(true);
                    this.watch();
                }
                Ok(Ok(CloudAnswer::CodeNeeded(pending))) => this.ask_for_code(pending),
                Ok(Err(error)) => this.show_cloud_error(&error),
                Err(_) => this.ask_for_password(None),
            }
        });
    }

    fn ask_for_code(&self, pending: Box<Pending>) {
        let page = &self.sign_in.page;
        page.set_title(tr("Verification code"));
        page.set_description(Some(match pending.sign_in.source {
            CodeSource::TapoApp => tr("TP-Link sent a code to the Tapo app on your phone."),
            CodeSource::Email => tr("TP-Link sent you a code by email."),
            CodeSource::Phone => tr("TP-Link sent you a code by text message."),
            CodeSource::Authenticator => tr("Open your authenticator app to get the code."),
        }));
        self.pending.replace(Some(pending));
        self.sign_in.ask_for_code(true);
        self.show_page(SIGN_IN_PAGE);
        self.sign_in.code.grab_focus();
    }

    fn show_cloud_error(&self, error: &CloudError) {
        let details = error.to_string();
        let description = match error {
            CloudError::UnknownAccount => tr("TP-Link does not know this email address."),
            CloudError::WrongPassword => tr("Check the email address and the password."),
            CloudError::Locked => tr("Too many attempts: the account is locked for a while."),
            _ => &details,
        };
        let description = glib::markup_escape_text(description);
        self.ask_for_password(Some((tr("TP-Link refused the sign-in"), &description)));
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
            Event::Connected(address, proof) => {
                self.status.show_waiting(tr("Waiting for the picture…"));
                self.change_settings(|settings| settings.address = Some(address));
                self.keep_account(proof);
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
                    tr("Sign in with your email address too. Without it, the camera needs “Third-Party Compatibility”, in the Tapo app: Me, Third-Party Services."),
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
    fn keep_account(self: &Rc<Self>, proof: Proof) {
        if !self.is_new_account.replace(false) {
            return;
        }
        let has_tokens = self
            .account
            .borrow()
            .as_ref()
            .is_some_and(AccountSecret::has_tokens);
        self.notify(match proof {
            Proof::Token => tr("Opened with the camera's access token"),
            Proof::Password if self.is_from_cloud.get() && !has_tokens => {
                tr("TP-Link gave no access token: opened with the account password")
            }
            Proof::Password => tr("Opened with the account password"),
        });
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

/// Catches typing mistakes; TP-Link decides on the rest.
fn is_email(text: &str) -> bool {
    text.is_ascii()
        && !text.contains(char::is_whitespace)
        && text
            .split_once('@')
            .is_some_and(|(name, domain)| !name.is_empty() && domain.contains('.'))
}

fn sign_in(cloud: Cloud, email: &str, password: String) -> Result<CloudAnswer, CloudError> {
    match cloud.sign_in(email, &password)? {
        SignIn::Done(account) => find_tokens(cloud, account, &password),
        SignIn::CodeNeeded(sign_in) => Ok(CloudAnswer::CodeNeeded(Box::new(Pending {
            cloud,
            sign_in,
            password,
        }))),
    }
}

fn confirm(pending: Pending, code: &str) -> Result<CloudAnswer, CloudError> {
    let account = pending.cloud.confirm(&pending.sign_in, code)?;
    find_tokens(pending.cloud, account, &pending.password)
}

fn find_tokens(cloud: Cloud, account: Account, password: &str) -> Result<CloudAnswer, CloudError> {
    let cameras = cloud.cameras(&account)?;
    for camera in &cameras {
        let has_token = camera.local_token.is_some();
        eprintln!("TP-Link camera {}: access token {has_token}", camera.model);
    }
    let tokens = cameras
        .iter()
        .filter_map(|camera| camera.local_token.as_deref());
    let secret = AccountSecret::from_password(password).with_tokens(tokens);
    Ok(CloudAnswer::SignedIn(Box::new(SignedIn {
        secret,
        cloud,
        account,
    })))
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
    /// Shows either the code or the account fields.
    fn ask_for_code(&self, asks: bool) {
        self.code.set_text("");
        self.code.set_visible(asks);
        self.email.set_visible(!asks);
        self.password.set_visible(!asks);
        self.address.set_visible(!asks);
    }

    fn new() -> Self {
        let email = adw::EntryRow::builder()
            .title(tr("TP-Link account email"))
            .input_purpose(gtk::InputPurpose::Email)
            .build();
        let code = adw::EntryRow::builder()
            .title(tr("Verification code"))
            .input_purpose(gtk::InputPurpose::Digits)
            .visible(false)
            .build();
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
        fields.append(&code);
        fields.append(&email);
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
            email,
            code,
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
        menu.append(Some(tr("Journal")), Some("win.journal"));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_an_email_address_from_a_typing_mistake() {
        assert!(is_email("poule@example.com"));
        for wrong in [
            "pouleéexample.com",
            "poule@",
            "@example.com",
            "poule @example.com",
        ] {
            assert!(!is_email(wrong), "{wrong}");
        }
    }
}

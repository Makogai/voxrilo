use crate::{
    choices::{self, CHOICES},
    guard::{Focus, Situation, verdict},
    options::Options,
    pages::{Facts, PAGES, SETTINGS_SIZE, SETUP_SIZE, SETUP_STEPS, id, settings_page, setup_page},
    recognizer::{ModelChoice, Recognizer, Request},
    trace::Trace,
    transcription::{JobId, Part, Resumed, Transcription},
};
use platform::{
    Card, CardButton, Field, FieldWatcher, HiddenWindow, MenuItem, Overlay, Phase, SingleInstance,
    Sound, Target, Tray, UiEvent, Waker, ask_before_uninstall, ask_to_allow_typing,
    autostart_enabled, copy_text, data_folder,
    hotkey::{CANDIDATES, ESCAPE_KEY, Registration, Shortcut, is_modifier_key},
    install, is_elevated_above_us, is_installed_copy, leave_menu, modifiers_down, open_with_shell,
    panel::{Panel, Widget},
    prepare_process, quit_running_copy, return_to_app, run_message_loop, set_autostart,
    set_light_theme, type_text, typing_allowed, update_menu, words,
};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
use voxrilo_asr::{
    EngineError, Transcript, default_threads, graphics_card,
    model::{DownloadError, MODELS, Model},
};
use voxrilo_audio::{AudioError, AudioEvent, Capture, Source, input_devices, read_wav};
use voxrilo_core::{
    language::{COMMON, LANGUAGES, is_spaced},
    live::{LiveText, Stage},
    session::{Action, Controller, Event, Indicator, InsertOutcome, SessionId, State},
    settings::{Position, Settings, Theme, Typing},
    text::{self, TextOptions},
};

const WEBSITE: &str = "https://makogai.github.io/voxrilo/";

const HOTKEY_DICTATE: i32 = 1;
const HOTKEY_CANCEL: i32 = 2;

const TIMER_RELEASE: usize = 1;
const TIMER_INSERT: usize = 2;
const TIMER_ANIMATE: usize = 3;
const TIMER_CARD: usize = 4;

/// How long the target app may take to describe its focused field.
const FIELD_REPLY_LIMIT: Duration = Duration::from_millis(1200);
/// How long to wait for the user to let go of Ctrl, Alt, Shift and Win.
const MODIFIER_LIMIT: Duration = Duration::from_secs(3);
const NOTICE_MS: u32 = 8000;
/// A forgotten microphone test ends by itself.
const TEST_LIMIT: Duration = Duration::from_secs(60);

mod command {
    pub const START: u32 = 1;
    pub const LAST_TEXT: u32 = 2;
    pub const COPY_LAST: u32 = 3;
    pub const SETTINGS: u32 = 5;
    pub const CONFIRM: u32 = 7;
    pub const QUIT: u32 = 6;
    pub const AUTO_LANGUAGE: u32 = 99;
    pub const LANGUAGE: u32 = 100;
    pub const MICROPHONE: u32 = 400;
    /// Option `o` of choice `c` is `CHOICE + c * CHOICE_STEP + o`.
    pub const CHOICE: u32 = 1000;
    pub const CHOICE_STEP: u32 = 20;
}

mod button {
    pub const DISMISS: u32 = 1;
    pub const INSERT: u32 = 2;
    pub const COPY: u32 = 3;
    pub const DOWNLOAD: u32 = 4;
    pub const ALLOW: u32 = 5;
}

/// News from other threads.
enum Note {
    Audio(SessionId, AudioEvent),
    Text(JobId, Result<Transcript, EngineError>),
    /// From microphone test number `.0`.
    Test(u64, AudioEvent),
    DownloadProgress(u8),
    DownloadEnded(Result<(), DownloadError>),
    Microphones(Vec<String>),
    /// Whether there is a dedicated graphics card.
    GraphicsCard(bool),
}

#[derive(Clone)]
struct Mailbox {
    notes: Sender<Note>,
    waker: Waker,
}

impl Mailbox {
    fn send(&self, note: Note) {
        // Fails only while the app is quitting.
        let _ = self.notes.send(note);
        self.waker.wake();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    Tray,
    Microphones,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Settings(usize),
    Setup(usize),
}

struct Download {
    model: &'static Model,
    percent: u8,
    cancel: Arc<AtomicBool>,
}

/// Where dictation began.
struct Origin {
    target: Option<Target>,
    field: Option<Field>,
}

enum InsertKind {
    /// The end of a session: only the original field will do.
    Session(SessionId),
    /// Words typed while the user is still speaking.
    Live,
    /// The user chose "Insert here": the focused field is the right one.
    Here,
}

struct PendingInsert {
    kind: InsertKind,
    text: String,
    ticket: u64,
    /// Outer `None` while the app has not answered.
    field: Option<Option<Field>>,
    asked: Instant,
}

/// Typing while the user speaks.
#[derive(Default)]
struct Live {
    text: LiveText,
    /// Released, but not typed yet.
    queue: String,
    /// The job looking at unfinished speech.
    look: Option<JobId>,
    /// The original field is gone. The rest waits for the end of the session.
    blocked: bool,
}

/// Joins texts from separate sessions.
fn joined(mut first: String, second: &str) -> String {
    if !first.is_empty() && !first.ends_with(char::is_whitespace) {
        first.push(' ');
    }
    first.push_str(second);
    first
}

struct App {
    window: HiddenWindow,
    overlay: Overlay,
    tray: Tray,
    controller: Controller,
    settings: Settings,
    settings_path: PathBuf,
    settings_read: Option<SystemTime>,
    models: PathBuf,
    fixture: Option<(Vec<f32>, u32)>,
    mailbox: Mailbox,
    notes: Receiver<Note>,
    recognizer: Recognizer,
    watcher: FieldWatcher,
    next_ticket: u64,
    shortcut: Shortcut,
    dictate_key: Option<Registration>,
    cancel_key: Option<Registration>,
    capture: Option<Capture>,
    recording: Vec<f32>,
    transcription: Transcription<Result<Transcript, EngineError>>,
    next_job: JobId,
    live: Option<Live>,
    /// Ends the jobs started since it was last replaced.
    abort: Arc<AtomicBool>,
    origin: Origin,
    origin_ticket: u64,
    pending: Option<PendingInsert>,
    last_text: String,
    offered: String,
    /// When the shortcut was last seen down.
    held_until: Instant,
    /// The user was told that the system does not let Voxrilo type yet.
    told_to_allow: bool,
    /// The offered text was never typed anywhere.
    undelivered: bool,
    /// Undelivered text whose card made way for a new session.
    kept: String,
    wanted_model: &'static Model,
    /// `None` until the graphics card was looked for.
    suggested_model: Option<usize>,
    download: Option<Download>,
    panel: Option<Panel>,
    view: View,
    /// Shown at the bottom of the panel.
    message: String,
    reading_keys: bool,
    test: Option<Capture>,
    test_number: u64,
    /// Newest first.
    test_levels: [f32; 16],
    heard: bool,
    /// As of the last look. Asking the system takes a while.
    microphones: Vec<String>,
    /// What the open menu shows.
    menu: MenuKind,
    /// Started after this copy has quit.
    successor: Option<PathBuf>,
    trace: Trace,
}

pub fn run(options: Options) -> Result<(), Box<dyn Error>> {
    let started = Instant::now();
    #[cfg(target_os = "linux")]
    if options.toggle && platform::toggle_running_copy() {
        return Ok(());
    }
    prepare_process();
    // A copy with its own data folder is independent, as in the tests.
    let mut instance = None;
    if options.data_dir.is_none() {
        instance = SingleInstance::acquire()?;
        if instance.is_none() {
            return Ok(());
        }
    }
    let mut app = App::new(options, started)?;
    app.trace.step("ready");
    run_message_loop(|event| app.on_event(event))?;
    let successor = app.successor.take();
    drop(app);
    drop(instance);
    if let Some(program) = successor {
        std::process::Command::new(program).spawn()?;
    }
    Ok(())
}

/// What the downloaded installer runs. Replaces an older copy.
pub fn install_and_start() -> Result<(), Box<dyn Error>> {
    const BUSY: &str = "Voxrilo is still running. Quit it first.";
    if !quit_running_copy() {
        return Err(BUSY.into());
    }
    // Its window closes a moment before the program ends.
    let until = Instant::now() + Duration::from_secs(5);
    while SingleInstance::acquire()?.is_none() {
        if Instant::now() > until {
            return Err(BUSY.into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let program = if is_installed_copy() {
        std::env::current_exe()?
    } else {
        install(env!("CARGO_PKG_VERSION"))?
    };
    // Someone who updates would otherwise see nothing happen.
    std::process::Command::new(program).arg("--show").spawn()?;
    Ok(())
}

pub fn uninstall() -> Result<(), Box<dyn Error>> {
    let Some(delete_data) = ask_before_uninstall() else {
        return Ok(());
    };
    if !quit_running_copy() {
        return Err("Voxrilo is still running. Quit it first.".into());
    }
    platform::uninstall()?;
    if delete_data {
        delete_user_data(&data_folder()?)?;
    }
    Ok(())
}

/// Deletes only files Voxrilo made, and folders only if nothing else is left.
fn delete_user_data(data: &Path) -> std::io::Result<()> {
    let models = data.join("models");
    let mut files = vec![data.join("config.toml")];
    for model in &MODELS {
        files.push(model.path(&models));
        files.push(model.path(&models).with_extension("part"));
    }
    for file in files {
        if file.exists() {
            fs::remove_file(file)?;
        }
    }
    // These fail if the user keeps something of their own there.
    let _ = fs::remove_dir(&models);
    let _ = fs::remove_dir(data);
    Ok(())
}

impl App {
    fn new(options: Options, started: Instant) -> Result<Self, Box<dyn Error>> {
        let data = match options.data_dir {
            Some(folder) => folder,
            None => data_folder()?,
        };
        let settings_path = data.join("config.toml");
        let (settings, problem) = match Settings::load(&settings_path) {
            Ok(settings) => (settings, None),
            // The file stays as it is, so the user can repair it.
            Err(e) => (Settings::default(), Some(e.to_string())),
        };
        let fixture = options.fixture.as_deref().map(read_wav).transpose()?;

        let window = HiddenWindow::new()?;
        let (shortcut, dictate_key, taken) = register_shortcut(&window, &settings.shortcut)?;
        let (sender, notes) = channel();
        let mailbox = Mailbox {
            notes: sender,
            waker: window.waker(),
        };
        let results = mailbox.clone();
        let mut app = Self {
            overlay: Overlay::new()?,
            tray: Tray::new(window.handle(), &format!("Voxrilo ({shortcut})"))?,
            controller: Controller::new(settings.activation),
            settings_read: modified(&settings_path),
            settings_path,
            models: data.join("models"),
            fixture,
            recognizer: Recognizer::new(move |id, result| results.send(Note::Text(id, result)))?,
            watcher: FieldWatcher::new(window.waker())?,
            next_ticket: 0,
            shortcut,
            dictate_key: Some(dictate_key),
            cancel_key: None,
            capture: None,
            recording: Vec::new(),
            transcription: Transcription::default(),
            next_job: 0,
            live: None,
            abort: Arc::default(),
            origin: Origin {
                target: None,
                field: None,
            },
            origin_ticket: 0,
            pending: None,
            last_text: String::new(),
            offered: String::new(),
            held_until: Instant::now(),
            told_to_allow: false,
            undelivered: false,
            kept: String::new(),
            wanted_model: chosen_model(&settings),
            suggested_model: None,
            download: None,
            panel: None,
            view: View::Settings(0),
            message: String::new(),
            reading_keys: false,
            test: None,
            test_number: 0,
            test_levels: [0.0; 16],
            heard: false,
            microphones: Vec::new(),
            menu: MenuKind::Other,
            successor: None,
            trace: Trace::new(options.trace.as_deref(), started)?,
            settings,
            mailbox,
            notes,
            window,
        };
        app.apply_look();
        app.look_for_microphones();
        if app.settings_read.is_none() {
            app.open(View::Setup(0));
        } else if let Some(problem) = problem {
            app.notice("Default settings are in use", &problem);
        } else if taken {
            let body = format!(
                "{} is taken, so Voxrilo uses {shortcut}.",
                app.settings.shortcut
            );
            app.notice("Another app uses your shortcut", &body);
        } else if !app.wanted_model.is_installed(&app.models) {
            app.offer_download();
        } else if options.show {
            app.open(View::Settings(0));
        }
        Ok(app)
    }

    /// Returns false to quit.
    fn on_event(&mut self, event: UiEvent) -> bool {
        match event {
            UiEvent::Wake => self.read_news(),
            UiEvent::Hotkey(HOTKEY_DICTATE) => {
                self.trace.step("shortcut");
                self.held_until = Instant::now();
                self.window.start_timer(TIMER_RELEASE, 15);
                // The words belong to the app behind the menu.
                leave_menu();
                self.begin_or(Event::ShortcutPressed);
            }
            UiEvent::Hotkey(_) => self.dispatch(Event::CancelRequested),
            UiEvent::Timer(TIMER_RELEASE) => {
                if self.shortcut.is_held() {
                    self.held_until = Instant::now();
                } else {
                    self.window.stop_timer(TIMER_RELEASE);
                    // On a busy computer the release is noticed late. A tap must
                    // not count as holding then, which would end the recording.
                    self.dispatch_at(Event::ShortcutReleased, self.held_until);
                }
            }
            UiEvent::Timer(TIMER_INSERT) => self.try_insert(),
            UiEvent::Timer(TIMER_ANIMATE) => drawn(self.overlay.tick()),
            UiEvent::Timer(TIMER_CARD) => self.close_card(),
            UiEvent::Timer(_) => {}
            UiEvent::TaskbarCreated => drawn(self.tray.restore()),
            UiEvent::OverlayClick(x, y) => {
                if let Some(id) = self.overlay.button_at(x, y) {
                    self.on_button(id);
                }
            }
            UiEvent::TrayMenu => self.on_menu(),
            UiEvent::MenuChosen(id) => return self.run_command(id),
            UiEvent::Suspending => self.dispatch(Event::CancelRequested),
            UiEvent::SecondInstance => self.open(View::Settings(0)),
            UiEvent::PanelClick(id) => return self.on_panel_click(id),
            UiEvent::PanelEdited(id::REPLACEMENTS) => self.read_replacements(),
            UiEvent::PanelEdited(_) => {}
            UiEvent::PanelKeys {
                key,
                ctrl,
                alt,
                shift,
                win,
            } => {
                self.on_shortcut_keys(key, Shortcut::from_keys(key, ctrl, alt, shift, win));
            }
            #[cfg(target_os = "linux")]
            UiEvent::Toggle => {
                leave_menu();
                self.begin_or(Event::ToggleRequested);
            }
            #[cfg(target_os = "linux")]
            UiEvent::Trouble(trouble) => {
                let (title, body) = trouble.text();
                self.notice(title, body);
            }
            UiEvent::PanelRescaled => self.refresh(),
            UiEvent::PanelClosed => self.close_panel(),
            UiEvent::SessionEnding => return false,
        }
        true
    }

    /// Passes on a start request, unless the speech model is still missing.
    fn begin_or(&mut self, event: Event) {
        if self.controller.state() == State::Idle {
            self.stop_test();
            if !self.wanted_model.is_installed(&self.models) {
                if self.download.is_some() {
                    return;
                }
                self.offer_download();
                return;
            }
            if !self.told_to_allow && !typing_allowed() {
                // Only once: without it, the text still appears on a card.
                self.told_to_allow = true;
                self.card(
                    "Allow Voxrilo to type for you",
                    "Turn on Voxrilo in the list that opens. Until then, your words \
                     appear here for you to copy.",
                    &[(button::ALLOW, "Allow"), (button::DISMISS, "Not now")],
                );
                return;
            }
            if self.undelivered {
                self.kept = std::mem::take(&mut self.offered);
            }
            self.close_card();
        }
        self.dispatch(event);
    }

    fn dispatch(&mut self, event: Event) {
        self.dispatch_at(event, Instant::now());
    }

    fn dispatch_at(&mut self, event: Event, when: Instant) {
        for action in self.controller.handle(event, when) {
            self.perform(action);
        }
        let state = self.controller.state();
        let recording = matches!(state, State::Starting | State::Listening);
        drawn(self.tray.set_recording(recording));
        // Escape belongs to other apps except during a session.
        if state == State::Idle {
            self.cancel_key = None;
        } else if self.cancel_key.is_none() {
            // If another app owns Escape, the shortcut still stops dictation.
            self.cancel_key =
                Registration::new(self.window.handle(), HOTKEY_CANCEL, Shortcut::ESCAPE).ok();
        }
        if state == State::Idle && !self.kept.is_empty() && !self.overlay.is_card() {
            let kept = std::mem::take(&mut self.kept);
            self.offer_undelivered(kept, InsertOutcome::TargetChanged);
        }
    }

    fn perform(&mut self, action: Action) {
        match action {
            Action::CaptureTarget(_) => {
                let target = Target::focused();
                if let Some(target) = target {
                    self.overlay.anchor_to(target.window());
                }
                self.origin = Origin {
                    target,
                    field: None,
                };
                self.origin_ticket = self.ask_field();
            }
            Action::StartAudio(id) => self.start_audio(id),
            Action::StopAudio(_) => {
                self.trace.step("stop");
                if let Some(capture) = &self.capture {
                    capture.stop();
                }
            }
            Action::DiscardAudio(_) => {
                self.stop_live();
                self.capture = None;
                self.recording = Vec::new();
                self.drop_jobs();
                self.transcription = Transcription::default();
                self.recognizer.release(self.settings.keep_model());
            }
            Action::Recognize(id) => {
                let samples = std::mem::take(&mut self.recording);
                if !samples.is_empty() && !self.transcription.has_draft() {
                    if self.live.as_mut().is_some_and(|l| l.look.take().is_some()) {
                        self.drop_jobs();
                    }
                    self.recognize(samples, usize::MAX);
                }
                self.transcription.finish();
                self.deliver_text(id);
            }
            Action::AbortRecognition(_) => self.drop_jobs(),
            Action::Insert(id, text) => {
                self.start_insert(InsertKind::Session(id), text);
            }
            Action::Show(indicator) => {
                let phase = match indicator {
                    Indicator::Starting => Phase::Starting,
                    Indicator::Listening => Phase::Listening,
                    Indicator::Finalizing => Phase::Writing,
                };
                if phase == Phase::Writing {
                    self.window.start_timer(TIMER_ANIMATE, 90);
                }
                drawn(self.overlay.show(phase));
                if phase == Phase::Listening && self.settings.sounds {
                    Sound::Start.play();
                }
                self.trace.step(match phase {
                    Phase::Starting => "indicator",
                    Phase::Listening => "listening",
                    _ => "writing",
                });
            }
            Action::Hide => {
                self.window.stop_timer(TIMER_ANIMATE);
                self.overlay.hide();
            }
            Action::OfferText { text, reason } => {
                let text = joined(std::mem::take(&mut self.kept), &text);
                self.offer_undelivered(text, reason);
            }
            Action::ReportError(message) => self.notice(&message, ""),
        }
    }

    /// Starts a job for `samples`, which end at `end` in the session.
    fn recognize(&mut self, samples: Vec<f32>, end: usize) {
        let count = samples.len();
        let job = self.submit(samples);
        self.transcription.started(job, count, end);
    }

    fn submit(&mut self, samples: Vec<f32>) -> JobId {
        self.next_job += 1;
        let request = Request {
            model: self.model_choice(),
            samples,
            language: self.settings.language.clone(),
            threads: match self.settings.threads {
                0 => default_threads(),
                n => n as usize,
            },
            abort: Arc::clone(&self.abort),
        };
        self.recognizer.transcribe(self.next_job, request);
        self.next_job
    }

    fn model_choice(&self) -> ModelChoice {
        ModelChoice {
            path: self.wanted_model.path(&self.models),
            graphics_card: self.settings.graphics_card,
        }
    }

    fn drop_jobs(&mut self) {
        self.abort.store(true, Ordering::Relaxed);
        self.abort = Arc::default();
    }

    fn source(&self) -> Source {
        match &self.fixture {
            Some((samples, rate)) => Source::Fixture {
                samples: samples.clone(),
                rate: *rate,
            },
            None => Source::Device(self.settings.microphone.clone()),
        }
    }

    fn start_audio(&mut self, id: SessionId) {
        self.live = (self.settings.typing == Typing::AsISpeak).then(Live::default);
        self.recognizer.warm(self.model_choice());
        let source = self.source();
        let mailbox = self.mailbox.clone();
        let started = Capture::start(
            source,
            self.settings.max_recording(),
            self.settings.stop_after_silence(),
            if self.settings.sounds {
                Sound::HEARD_FOR
            } else {
                Duration::ZERO
            },
            move |event| mailbox.send(Note::Audio(id, event)),
        );
        match started {
            Ok(capture) => self.capture = Some(capture),
            Err(e) => {
                let error = AudioError::Other(e.to_string());
                self.mailbox
                    .send(Note::Audio(id, AudioEvent::Failed(error)));
            }
        }
    }

    fn read_news(&mut self) {
        while let Some((ticket, field)) = self.watcher.reply() {
            self.on_field(ticket, field);
        }
        while let Ok(note) = self.notes.try_recv() {
            match note {
                Note::Audio(id, event) if id == self.controller.session() => {
                    self.on_audio(id, event)
                }
                // From a session that is already over.
                Note::Audio(..) => {}
                Note::Text(job, result) => {
                    self.on_result(job, result);
                    self.deliver_text(self.controller.session());
                }
                Note::Test(number, event) if number == self.test_number => self.on_test(event),
                Note::Test(..) => {}
                Note::Microphones(found) => self.on_microphones(found),
                Note::GraphicsCard(true) => {
                    self.suggested_model = Some(ACCURATE);
                    // Never override what the user picked.
                    let untouched = std::ptr::eq(self.wanted_model, chosen_model(&self.settings));
                    if untouched && !self.settings_path.exists() && self.download.is_none() {
                        self.wanted_model = &MODELS[ACCURATE];
                    }
                    self.refresh();
                }
                Note::GraphicsCard(false) => {}
                Note::DownloadProgress(percent) => {
                    if let Some(download) = &mut self.download {
                        download.percent = percent;
                        if self.panel.is_some() {
                            self.refresh();
                        } else if self.controller.state() == State::Idle {
                            drawn(self.overlay.show(Phase::Downloading(percent)));
                        }
                    }
                }
                Note::DownloadEnded(result) => {
                    let model = self.download.take().map(|d| d.model);
                    if self.controller.state() == State::Idle {
                        self.overlay.hide();
                    }
                    match (result, model) {
                        (Ok(()), Some(model)) => {
                            self.use_model(model);
                            let body = format!("Press {} and start talking.", self.shortcut);
                            self.tell(&format!("{} is ready", model.name), &body);
                        }
                        (Err(DownloadError::Cancelled), _) | (Ok(()), None) => self.refresh(),
                        (Err(e), _) => self.tell(&e.to_string(), "Try again later."),
                    }
                }
            }
        }
    }

    fn on_audio(&mut self, id: SessionId, event: AudioEvent) {
        match event {
            AudioEvent::Ready => {
                self.trace.step("microphone");
                self.dispatch(Event::AudioReady(id));
                self.look_again();
            }
            AudioEvent::Level(level) => drawn(self.overlay.set_level(level)),
            // The recording is about to be handed over whole.
            AudioEvent::Paused { .. } | AudioEvent::Resumed
                if self.controller.state() != State::Listening =>
            {
                self.transcription.drop_draft();
            }
            // Recognizing at each pause means the text is often ready by the
            // time the session ends.
            AudioEvent::Paused { samples, end } => {
                // The new job covers all that an unfinished look would.
                if self.live.as_mut().is_some_and(|l| l.look.take().is_some()) {
                    self.drop_jobs();
                }
                self.recognize(samples, end);
            }
            AudioEvent::Snapshot(samples) => {
                if self.controller.state() == State::Listening && self.live.is_some() {
                    let job = self.submit(samples);
                    if let Some(live) = &mut self.live {
                        live.look = Some(job);
                    }
                }
            }
            AudioEvent::Resumed => {
                match self.transcription.resumed() {
                    Resumed::Drop => self.drop_jobs(),
                    Resumed::Keep { end, recognized } => {
                        if let Some(live) = self.live.as_mut().filter(|_| recognized) {
                            live.text.end_segment();
                        }
                        // Later drafts can be dropped without losing this one.
                        self.abort = Arc::default();
                        if let Some(capture) = &self.capture {
                            capture.commit(end);
                        }
                    }
                    Resumed::Nothing => {}
                }
                self.look_again();
            }
            AudioEvent::SpeechEnded => self.dispatch(Event::SpeechEnded(id)),
            AudioEvent::LimitReached => self.dispatch(Event::DurationLimitReached(id)),
            AudioEvent::Finished(recording) => {
                self.trace.step("recorded");
                if self.settings.sounds {
                    Sound::Stop.play();
                }
                self.capture = None;
                self.recording = recording.samples;
                self.dispatch(Event::AudioFinished {
                    id,
                    had_speech: recording.had_speech,
                });
                // Empty if it went to the recognizer. If the session was cancelled
                // just before, nobody else would free it.
                self.recording = Vec::new();
                if !recording.had_speech {
                    self.stop_live();
                    self.recognizer.release(self.settings.keep_model());
                }
            }
            AudioEvent::Failed(error) => {
                self.capture = None;
                self.dispatch(Event::AudioFailed(id, error.to_string()));
            }
        }
    }

    /// Asks for the speech so far, to type along. The next request follows the
    /// result, so slow computers get fewer looks instead of a backlog.
    fn look_again(&self) {
        if let (Some(live), Some(capture)) = (&self.live, &self.capture)
            && live.look.is_none()
            && self.controller.state() == State::Listening
        {
            capture.snapshot();
        }
    }

    fn on_result(&mut self, job: JobId, result: Result<Transcript, EngineError>) {
        let options = TextOptions {
            trailing_space: false,
            ..self.settings.text_options()
        };
        let words = result
            .as_ref()
            .ok()
            .filter(|_| self.live.is_some())
            .map(|t| {
                let words = text::finish(&t.text, &t.language, options);
                (
                    text::replace(&words, &self.settings.replacements),
                    is_spaced(&t.language),
                )
            });
        let looked = self.live.as_ref().is_some_and(|l| l.look == Some(job));
        let part = if looked {
            None
        } else {
            self.transcription.completed(job, result)
        };
        let Some(live) = &mut self.live else { return };
        if let Some((words, spaced)) = words.filter(|_| looked || part.is_some()) {
            let stage = if looked {
                Stage::Speaking
            } else {
                Stage::Paused
            };
            live.queue
                .push_str(&live.text.update(&words, spaced, stage));
        }
        if part == Some(Part::Segment) {
            live.text.end_segment();
        }
        if looked {
            live.look = None;
            self.look_again();
        }
        self.type_queued();
    }

    fn type_queued(&mut self) {
        // At the end of a session the rest goes out with the final insertion.
        if self.pending.is_some() || self.controller.state() != State::Listening {
            return;
        }
        if let Some(live) = self
            .live
            .as_mut()
            .filter(|l| !l.blocked && !l.queue.is_empty())
        {
            let text = std::mem::take(&mut live.queue);
            self.start_insert(InsertKind::Live, text);
        }
    }

    /// Ends typing along and returns what was released but not typed.
    fn stop_live(&mut self) -> Option<(String, LiveText)> {
        let live = self.live.take()?;
        let waiting = self.pending.take_if(|p| matches!(p.kind, InsertKind::Live));
        let mut rest = waiting.map(|p| p.text).unwrap_or_default();
        rest.push_str(&live.queue);
        Some((rest, live.text))
    }

    /// Hands over the text once every part of the session is recognized.
    fn deliver_text(&mut self, id: SessionId) {
        let Some(parts) = self.transcription.take() else {
            return;
        };
        self.trace.step("recognized");
        self.recognizer.release(self.settings.keep_model());
        match parts.into_iter().collect::<Result<Vec<_>, _>>() {
            Ok(parts) => {
                let parts: Vec<_> = parts
                    .iter()
                    .map(|t| (t.text.as_str(), t.language.as_str()))
                    .collect();
                let text = text::join(&parts, self.settings.text_options());
                let mut text = text::replace(&text, &self.settings.replacements);
                if !text.is_empty() {
                    self.last_text.clone_from(&text);
                }
                if let Some((rest, mut live)) = self.stop_live() {
                    let space = text.ends_with(' ');
                    text = rest + &live.finish();
                    if space {
                        text.push(' ');
                    }
                }
                self.dispatch(Event::TextReady(id, text));
            }
            Err(e) => {
                self.stop_live();
                self.dispatch(Event::RecognitionFailed(id, e.to_string()));
            }
        }
    }

    fn ask_field(&mut self) -> u64 {
        self.next_ticket += 1;
        self.watcher.ask(self.next_ticket);
        self.next_ticket
    }

    fn on_field(&mut self, ticket: u64, field: Option<Field>) {
        if ticket == self.origin_ticket {
            let secure = field.as_ref().is_some_and(|f| f.is_password);
            self.origin.field = field;
            let recording = matches!(self.controller.state(), State::Starting | State::Listening);
            if secure && recording {
                let message = "Voxrilo does not type into password fields.".to_owned();
                self.dispatch(Event::AudioFailed(self.controller.session(), message));
            }
        } else if let Some(pending) = self.pending.as_mut().filter(|p| p.ticket == ticket) {
            pending.field = Some(field);
            self.try_insert();
        }
    }

    fn start_insert(&mut self, kind: InsertKind, text: String) {
        // Always asked afresh: the user may have moved on to a password field in
        // the same window since the recording stopped.
        let ticket = self.ask_field();
        self.pending = Some(PendingInsert {
            kind,
            text,
            ticket,
            field: None,
            asked: Instant::now(),
        });
        self.window.start_timer(TIMER_INSERT, 15);
        self.try_insert();
    }

    /// Types the pending text once the field is known and no modifier is held.
    fn try_insert(&mut self) {
        let Some(pending) = &self.pending else { return };
        let waited = pending.asked.elapsed();
        if pending.field.is_none() && waited < FIELD_REPLY_LIMIT {
            return;
        }
        let held = modifiers_down();
        // Someone who holds the shortcut to talk may hold it for long.
        let live = matches!(pending.kind, InsertKind::Live);
        if held && (live || waited < MODIFIER_LIMIT) {
            return;
        }
        let Some(pending) = self.pending.take() else {
            return;
        };
        self.window.stop_timer(TIMER_INSERT);

        let now = Target::focused();
        let here = matches!(pending.kind, InsertKind::Here);
        let field = pending.field.flatten();
        // Without a text field at the start, any in that window will do, and
        // the first one used takes its place.
        let started_nowhere = self.origin.field.as_ref().is_some_and(|f| !f.takes_text);
        let same_window = match (&now, &self.origin.target) {
            (Some(now), Some(before)) if started_nowhere => now.shares_window(before),
            (now, before) => now == before,
        };
        let outcome = verdict(Situation {
            same_window: now.is_some() && (here || same_window),
            elevated: now.is_some_and(|t| is_elevated_above_us(t.process())),
            started_in: match &self.origin.field {
                Some(f) if !here && f.takes_text => Some(&f.id),
                _ => None,
            },
            now: field.as_ref().map(|f| Focus {
                id: &f.id,
                is_password: f.is_password,
                takes_text: f.takes_text,
            }),
            allow_unverified: self.settings.type_into_unverified_fields,
        });
        let outcome = match outcome {
            InsertOutcome::Inserted if held || type_text(&pending.text).is_err() => {
                InsertOutcome::Failed
            }
            other => other,
        };
        self.trace
            .step(if outcome == InsertOutcome::Inserted && live {
                "typed"
            } else if outcome == InsertOutcome::Inserted {
                "inserted"
            } else {
                "not-inserted"
            });
        if outcome == InsertOutcome::Inserted && !here && started_nowhere {
            self.origin = Origin { target: now, field };
        }
        match pending.kind {
            InsertKind::Session(id) => self.dispatch(Event::InsertFinished(id, outcome)),
            InsertKind::Live if outcome == InsertOutcome::Inserted => self.type_queued(),
            InsertKind::Live => {
                if let Some(live) = &mut self.live {
                    live.queue.insert_str(0, &pending.text);
                    // The user may still click into a text field. The next words
                    // look again.
                    live.blocked = outcome != InsertOutcome::NoTextField;
                }
            }
            InsertKind::Here if outcome == InsertOutcome::Inserted => {}
            InsertKind::Here => self.offer_undelivered(pending.text, outcome),
        }
    }

    /// Offers text that would otherwise be lost. It comes back after the next
    /// session, until the user has decided.
    fn offer_undelivered(&mut self, text: String, reason: InsertOutcome) {
        self.offer(text, reason);
        self.undelivered = true;
    }

    fn offer(&mut self, text: String, reason: InsertOutcome) {
        let title = match reason {
            InsertOutcome::Failed | InsertOutcome::Unverified if !typing_allowed() => {
                let buttons = [
                    (button::COPY, "Copy"),
                    (button::ALLOW, "Allow typing"),
                    (button::DISMISS, "Dismiss"),
                ];
                let title = "Voxrilo is not allowed to type yet";
                self.card(title, text.trim_end(), &buttons);
                self.offered = text;
                return;
            }
            InsertOutcome::TargetChanged => {
                "Click where the text should go, then choose Insert here"
            }
            InsertOutcome::NoTextField => "Click into a text field, then choose Insert here",
            InsertOutcome::SecureField => "Voxrilo does not type into password fields",
            InsertOutcome::Elevated => words::ELEVATED,
            InsertOutcome::Unverified => "This app did not say what kind of field this is",
            InsertOutcome::Failed | InsertOutcome::Inserted => "The text could not be typed",
        };
        let buttons = [
            (button::INSERT, "Insert here"),
            (button::COPY, "Copy"),
            (button::DISMISS, "Dismiss"),
        ];
        self.card(title, text.trim_end(), &buttons);
        self.offered = text;
    }

    fn offer_download(&mut self) {
        let model = self.wanted_model;
        let title = format!("Download the {} speech model?", model.name);
        let body = format!(
            "{} MB from huggingface.co, once. After that, Voxrilo works offline.",
            model.size.div_ceil(1_000_000)
        );
        self.card(
            &title,
            &body,
            &[(button::DOWNLOAD, "Download"), (button::DISMISS, "Not now")],
        );
    }

    /// A message that goes away by itself.
    fn notice(&mut self, title: &str, body: &str) {
        self.card(title, body, &[(button::DISMISS, "OK")]);
        self.window.start_timer(TIMER_CARD, NOTICE_MS);
    }

    fn card(&mut self, title: &str, body: &str, buttons: &[(u32, &str)]) {
        self.window.stop_timer(TIMER_CARD);
        let buttons = buttons
            .iter()
            .map(|(id, label)| CardButton {
                id: *id,
                label: (*label).into(),
            })
            .collect();
        drawn(self.overlay.show_card(Card {
            title: title.into(),
            body: body.into(),
            buttons,
        }));
    }

    fn close_card(&mut self) {
        self.window.stop_timer(TIMER_CARD);
        self.offered.clear();
        self.undelivered = false;
        if self.overlay.is_card() {
            self.overlay.hide();
        }
    }

    fn on_button(&mut self, id: u32) {
        let text = std::mem::take(&mut self.offered);
        self.close_card();
        match id {
            button::INSERT => self.start_insert(InsertKind::Here, text),
            button::COPY => self.copy(&text),
            button::DOWNLOAD => self.start_download(self.wanted_model),
            button::ALLOW => ask_to_allow_typing(),
            _ => {}
        }
    }

    fn copy(&mut self, text: &str) {
        if let Err(e) = copy_text(self.window.handle(), text.trim_end()) {
            self.offer(text.to_owned(), InsertOutcome::Failed);
            eprintln!("clipboard: {e}");
        }
    }

    fn start_download(&mut self, model: &'static Model) {
        if self.download.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.download = Some(Download {
            model,
            percent: 0,
            cancel: Arc::clone(&cancel),
        });
        if self.panel.is_some() {
            self.refresh();
        } else {
            drawn(self.overlay.show(Phase::Downloading(0)));
        }
        let (folder, mailbox) = (self.models.clone(), self.mailbox.clone());
        thread::spawn(move || {
            let mut shown = 0;
            let result = model.download(&folder, &cancel, |bytes| {
                let percent = (bytes * 100 / model.size) as u8;
                if percent != shown {
                    shown = percent;
                    mailbox.send(Note::DownloadProgress(percent));
                }
            });
            mailbox.send(Note::DownloadEnded(result));
        });
    }

    fn on_menu(&mut self) {
        self.reload_settings();
        self.menu = MenuKind::Tray;
        drawn(self.tray.open_menu(self.tray_items()));
        self.look_for_microphones();
    }

    /// Asks in the background; the answer updates an open menu.
    fn look_for_microphones(&self) {
        let mailbox = self.mailbox.clone();
        thread::spawn(move || mailbox.send(Note::Microphones(input_devices())));
    }

    fn on_microphones(&mut self, found: Vec<String>) {
        if found == self.microphones {
            return;
        }
        self.microphones = found;
        match self.menu {
            MenuKind::Tray => update_menu(self.tray_items()),
            MenuKind::Microphones => update_menu(self.microphone_items()),
            MenuKind::Other => {}
        }
    }

    /// Carries out a menu choice. Returns false to quit.
    fn run_command(&mut self, chosen: u32) -> bool {
        match chosen {
            command::START => {
                return_to_app();
                self.begin_or(Event::ToggleRequested);
            }
            // Its card is open already.
            command::LAST_TEXT if self.undelivered => {}
            command::LAST_TEXT => self.offer(self.last_text.clone(), InsertOutcome::TargetChanged),
            command::COPY_LAST => self.copy(&self.last_text.clone()),
            command::CONFIRM => self.reset_settings(),
            command::SETTINGS => self.open(View::Settings(0)),
            command::QUIT => return false,
            id @ command::CHOICE.. => {
                let id = id - command::CHOICE;
                if let Some(choice) = CHOICES.get((id / command::CHOICE_STEP) as usize) {
                    (choice.set)(&mut self.settings, (id % command::CHOICE_STEP) as usize);
                    self.settings_changed();
                }
            }
            id @ command::MICROPHONE.. => {
                let index = (id - command::MICROPHONE) as usize;
                // Entry 0 is the system default, stored as an empty name.
                self.settings.microphone = index
                    .checked_sub(1)
                    .and_then(|i| self.microphones.get(i))
                    .cloned()
                    .unwrap_or_default();
                self.settings_changed();
                if self.test.is_some() {
                    self.start_test();
                }
            }
            command::AUTO_LANGUAGE => {
                self.settings.language = "auto".into();
                self.settings_changed();
            }
            id => {
                if let Some((code, _)) = LANGUAGES.get(id.wrapping_sub(command::LANGUAGE) as usize)
                {
                    self.settings.language = (*code).into();
                    self.settings_changed();
                }
            }
        }
        true
    }

    fn toggle_autostart(&mut self) {
        let result = std::env::current_exe()
            .map_err(platform::Error::from)
            .and_then(|program| set_autostart(&program, !autostart_enabled()));
        match result {
            Ok(()) => self.refresh(),
            Err(e) => self.tell("The startup setting could not be changed", &e.to_string()),
        }
    }

    /// Applies and stores settings after any change.
    fn settings_changed(&mut self) {
        self.controller.set_activation(self.settings.activation);
        self.apply_look();
        self.save_settings();
        self.refresh();
    }

    fn apply_look(&mut self) {
        set_light_theme(match self.settings.theme {
            Theme::System => None,
            Theme::Light => Some(true),
            Theme::Dark => Some(false),
        });
        self.overlay
            .set_at_top(self.settings.position == Position::Top);
    }

    fn use_model(&mut self, model: &'static Model) {
        self.wanted_model = model;
        self.settings.model = model.id.into();
        self.settings_changed();
        self.prepare_model();
    }

    /// Loads the model ahead of time. A graphics card needs several seconds for
    /// its very first use, which should not delay the first dictation.
    fn prepare_model(&self) {
        self.recognizer.warm(self.model_choice());
        self.recognizer.release(self.settings.keep_model());
    }

    fn open(&mut self, view: View) {
        self.close_card();
        if self.panel.is_none() {
            match Panel::new("Voxrilo") {
                Ok(panel) => self.panel = Some(panel),
                Err(e) => {
                    self.notice("The window could not be opened", &e.to_string());
                    return;
                }
            }
        }
        self.show_view(view);
        if let Some(panel) = &self.panel {
            panel.bring_to_front();
        }
    }

    fn show_view(&mut self, view: View) {
        self.stop_test();
        self.stop_reading_keys();
        self.message.clear();
        self.heard = false;
        self.view = view;
        self.prepare_view();
        self.refresh();
        if let (View::Setup(step), Some(panel)) = (view, &self.panel) {
            let last = step + 1 == SETUP_STEPS;
            panel.focus(if last { id::TRY } else { id::NEXT });
        }
    }

    fn prepare_view(&mut self) {
        match self.view {
            // Looking for a card loads its driver, so only where it matters.
            View::Setup(_) | View::Settings(3)
                if self.suggested_model.is_none() && self.settings.graphics_card =>
            {
                self.suggested_model = Some(BALANCED);
                let mailbox = self.mailbox.clone();
                thread::spawn(move || {
                    mailbox.send(Note::GraphicsCard(graphics_card().is_some()));
                });
            }
            View::Setup(2) => {
                self.settings.model = self.wanted_model.id.into();
                self.prepare_model();
            }
            _ => {}
        }
    }

    fn close_panel(&mut self) {
        self.read_replacements();
        self.stop_test();
        self.stop_reading_keys();
        self.panel = None;
        // Setup does not come back once it was closed.
        if !self.settings_path.exists() {
            self.save_settings();
        }
    }

    /// Redraws the panel, if it is open.
    fn refresh(&mut self) {
        if self.panel.is_none() {
            return;
        }
        let (size, widgets) = self.widgets();
        if let Some(panel) = &mut self.panel {
            drawn(panel.show(size, widgets));
        }
    }

    fn widgets(&self) -> ((f32, f32), Vec<Widget>) {
        let facts = Facts {
            settings: &self.settings,
            model: self.wanted_model,
            suggested: self.suggested_model.unwrap_or(BALANCED),
            installed_models: MODELS.each_ref().map(|m| m.is_installed(&self.models)),
            download: self.download.as_ref().map(|d| (d.model, d.percent)),
            shortcut: self.shortcut.to_string(),
            reading_keys: self.reading_keys,
            testing: self.test.is_some(),
            heard: self.heard,
            autostart: autostart_enabled(),
            installed: is_installed_copy(),
            typing_allowed: typing_allowed(),
            message: &self.message,
        };
        match self.view {
            View::Settings(page) => (SETTINGS_SIZE, settings_page(page, &facts)),
            View::Setup(step) => (SETUP_SIZE, setup_page(step, &facts)),
        }
    }

    /// Says something in the panel if it is open, else on a card.
    fn tell(&mut self, title: &str, body: &str) {
        if self.panel.is_some() {
            self.message = if body.is_empty() {
                title.into()
            } else {
                format!("{title}. {body}")
            };
            self.refresh();
        } else {
            self.notice(title, body);
        }
    }

    /// Returns false to quit.
    fn on_panel_click(&mut self, clicked: u32) -> bool {
        let within = |first: u32, count: usize| {
            clicked
                .checked_sub(first)
                .map(|i| i as usize)
                .filter(|i| *i < count)
        };
        if let Some(page) = within(id::PAGE, PAGES.len()) {
            self.read_replacements();
            self.show_view(View::Settings(page));
        } else if let Some(choice) = within(id::CHOICE, CHOICES.len()) {
            self.open_list(clicked, MenuKind::Other, self.choice_items(choice));
        } else if let Some(index) = within(id::SWITCH, choices::SWITCHES) {
            if let Some(on) = choices::switch(&mut self.settings, index) {
                *on = !*on;
                if index == choices::SOUNDS && *on {
                    Sound::Start.play();
                }
            }
            self.settings_changed();
        } else if let Some(index) = within(id::MODEL, MODELS.len()) {
            self.pick_model(&MODELS[index]);
        } else if let Some(index) = within(id::REMOVE_MODEL, MODELS.len()) {
            self.remove_model(&MODELS[index]);
        } else {
            return self.on_panel_button(clicked);
        }
        true
    }

    fn on_panel_button(&mut self, clicked: u32) -> bool {
        match clicked {
            id::AUTOSTART => self.toggle_autostart(),
            id::INSTALL => match install(env!("CARGO_PKG_VERSION")) {
                Ok(program) => {
                    self.close_panel();
                    self.successor = Some(program);
                    return false;
                }
                Err(e) => self.tell("Voxrilo could not be installed", &e.to_string()),
            },
            id::SHORTCUT if self.reading_keys => {
                self.stop_reading_keys();
                self.refresh();
            }
            id::SHORTCUT => {
                self.reading_keys = true;
                // Or pressing the current shortcut would start dictation.
                self.dictate_key = None;
                self.message = "Press the new shortcut, or Esc to keep the old one.".into();
                if let Some(panel) = &self.panel {
                    panel.read_keys(true);
                }
                self.refresh();
            }
            id::DEFAULT_SHORTCUT => {
                let mut known = CANDIDATES.iter().filter_map(|c| Shortcut::parse(c));
                if let Some(first) = known.find(|s| !s.types_a_character()) {
                    self.change_shortcut(first);
                }
            }
            id::MICROPHONE => {
                self.open_list(clicked, MenuKind::Microphones, self.microphone_items());
                self.look_for_microphones();
            }
            id::LANGUAGE => self.open_list(clicked, MenuKind::Other, self.language_items()),
            id::TEST if self.test.is_some() => {
                self.stop_test();
                self.refresh();
            }
            id::TEST => self.start_test(),
            id::DATA_FOLDER => {
                if let Some(folder) = self.settings_path.parent() {
                    open_with_shell(folder);
                }
            }
            id::SETTINGS_FILE => {
                self.save_settings();
                open_with_shell(&self.settings_path);
            }
            id::WEBSITE => open_with_shell(Path::new(WEBSITE)),
            id::ALLOW_TYPING => ask_to_allow_typing(),
            id::SETUP => self.show_view(View::Setup(0)),
            id::RESET => {
                let confirm = item(
                    command::CONFIRM,
                    "Reset all settings now".into(),
                    false,
                    true,
                );
                self.open_list(clicked, MenuKind::Other, vec![confirm]);
            }
            id::CANCEL_DOWNLOAD => {
                if let Some(download) = &self.download {
                    download.cancel.store(true, Ordering::Relaxed);
                }
            }
            id::BACK => {
                if let View::Setup(step) = self.view {
                    self.show_view(View::Setup(step.saturating_sub(1)));
                }
            }
            id::NEXT => self.next_step(),
            _ => {}
        }
        true
    }

    fn next_step(&mut self) {
        let View::Setup(step) = self.view else { return };
        if step == 1 && !self.wanted_model.is_installed(&self.models) {
            self.start_download(self.wanted_model);
        } else if step + 1 < SETUP_STEPS {
            self.show_view(View::Setup(step + 1));
        } else {
            self.save_settings();
            self.close_panel();
        }
    }

    fn open_list(&mut self, button: u32, kind: MenuKind, items: Vec<MenuItem>) {
        self.menu = kind;
        if let Some(panel) = &self.panel {
            drawn(panel.open_list(button, items));
        }
    }

    fn pick_model(&mut self, model: &'static Model) {
        if model.is_installed(&self.models) {
            self.use_model(model);
        } else if matches!(self.view, View::Setup(_)) {
            // Setup downloads with the main button.
            self.wanted_model = model;
            self.refresh();
        } else {
            self.start_download(model);
        }
    }

    fn remove_model(&mut self, model: &'static Model) {
        if std::ptr::eq(model, self.wanted_model) {
            return;
        }
        match fs::remove_file(model.path(&self.models)) {
            Ok(()) => self.tell(&format!("{} was removed", model.name), ""),
            Err(e) => self.tell("The model could not be removed", &e.to_string()),
        }
    }

    fn reset_settings(&mut self) {
        let shortcut = std::mem::take(&mut self.settings.shortcut);
        self.settings = Settings {
            shortcut,
            ..Settings::default()
        };
        self.wanted_model = chosen_model(&self.settings);
        self.settings_changed();
        self.tell(
            "Settings are back to their defaults",
            "Your shortcut was kept.",
        );
    }

    fn read_replacements(&mut self) {
        let Some(text) = self.panel.as_ref().and_then(|p| p.text(id::REPLACEMENTS)) else {
            return;
        };
        let (replacements, mistakes) = text::read_replacements(&text);
        self.message = match mistakes.first() {
            Some(line) => format!("Not used, because it has no \"=\" with words around it: {line}"),
            None => String::new(),
        };
        if replacements != self.settings.replacements {
            self.settings.replacements = replacements;
            self.save_settings();
        }
        self.refresh();
    }

    fn start_test(&mut self) {
        self.stop_test();
        if self.controller.state() != State::Idle {
            return;
        }
        self.test_number += 1;
        self.test_levels = [0.0; 16];
        self.heard = false;
        self.message.clear();
        let (number, mailbox) = (self.test_number, self.mailbox.clone());
        let started = Capture::start(
            self.source(),
            TEST_LIMIT,
            None,
            Duration::ZERO,
            move |event| {
                mailbox.send(Note::Test(number, event));
            },
        );
        match started {
            Ok(capture) => self.test = Some(capture),
            Err(e) => self.message = e.to_string(),
        }
        self.refresh();
    }

    /// Dropping the capture closes the microphone and discards the sound.
    fn stop_test(&mut self) {
        self.test = None;
        self.test_number += 1;
    }

    fn on_test(&mut self, event: AudioEvent) {
        match event {
            AudioEvent::Level(level) => {
                self.test_levels.rotate_right(1);
                self.test_levels[0] = level;
                if let Some(panel) = &self.panel {
                    let count = if matches!(self.view, View::Setup(_)) {
                        10
                    } else {
                        16
                    };
                    panel.set_levels(&self.test_levels[..count]);
                }
            }
            AudioEvent::Paused { .. } => {
                self.heard = true;
                self.message = "Your microphone works.".into();
                self.refresh();
            }
            AudioEvent::LimitReached => {
                self.stop_test();
                self.refresh();
            }
            AudioEvent::Failed(error) => {
                self.stop_test();
                self.tell(&error.to_string(), "");
            }
            _ => {}
        }
    }

    fn on_shortcut_keys(&mut self, key: u16, shortcut: Option<Shortcut>) {
        // Shift and the like alone are only the beginning.
        if !self.reading_keys || is_modifier_key(key) {
            return;
        }
        match shortcut {
            _ if key == ESCAPE_KEY => {
                self.stop_reading_keys();
                self.refresh();
            }
            Some(shortcut) if !shortcut.types_a_character() => {
                self.stop_reading_keys();
                self.change_shortcut(shortcut);
            }
            Some(shortcut) => {
                self.tell(
                    &format!("{shortcut} types a character on your keyboard"),
                    "Try another.",
                );
            }
            None => self.tell(words::SHORTCUT_RULE, ""),
        }
    }

    fn stop_reading_keys(&mut self) {
        if !self.reading_keys {
            return;
        }
        self.reading_keys = false;
        self.message.clear();
        if let Some(panel) = &self.panel {
            panel.read_keys(false);
        }
        self.dictate_key =
            Registration::new(self.window.handle(), HOTKEY_DICTATE, self.shortcut).ok();
    }

    fn choice_items(&self, index: usize) -> Vec<MenuItem> {
        let choice = &CHOICES[index];
        let current = (choice.get)(&self.settings);
        let first = command::CHOICE + index as u32 * command::CHOICE_STEP;
        (first..)
            .zip(choice.options)
            .enumerate()
            .map(|(i, (id, label))| item(id, (*label).into(), current == Some(i), true))
            .collect()
    }

    fn language_items(&self) -> Vec<MenuItem> {
        let language = |(id, (code, name)): (u32, &(&str, &str))| {
            item(id, (*name).into(), self.settings.language == *code, true)
        };
        let automatic = self.settings.language == "auto";
        let mut items = vec![item(
            command::AUTO_LANGUAGE,
            "Detect automatically".into(),
            automatic,
            true,
        )];
        items.extend(
            (command::LANGUAGE..)
                .zip(&LANGUAGES)
                .take(COMMON)
                .map(language),
        );
        let more = (command::LANGUAGE..)
            .zip(&LANGUAGES)
            .skip(COMMON)
            .map(language)
            .collect();
        items.push(MenuItem::Submenu {
            label: "More languages".into(),
            value: String::new(),
            items: more,
        });
        items
    }

    fn microphone_items(&self) -> Vec<MenuItem> {
        let current = &self.settings.microphone;
        let default = "System default".into();
        let mut items = vec![item(command::MICROPHONE, default, current.is_empty(), true)];
        items.extend(
            (command::MICROPHONE + 1..)
                .zip(&self.microphones)
                .map(|(id, name)| item(id, name.clone(), name == current, true)),
        );
        items
    }

    fn tray_items(&self) -> Vec<MenuItem> {
        let idle = self.controller.state() == State::Idle;
        let has_text = !self.last_text.is_empty();
        let verb = if idle {
            "Start dictating"
        } else {
            "Stop dictating"
        };
        let submenu = |label: &str, value: &str, items| MenuItem::Submenu {
            label: label.into(),
            value: value.into(),
            items,
        };
        let microphone = match self.settings.microphone.as_str() {
            "" => "System default",
            name => name,
        };
        let language = match self.settings.language.as_str() {
            "auto" => "Automatic",
            code => LANGUAGES
                .iter()
                .find(|(c, _)| *c == code)
                .map_or(code, |(_, name)| name),
        };
        let typing = CHOICES[choices::TYPING].current(&self.settings);
        vec![
            item(
                command::START,
                format!("{verb}\t{}", self.shortcut),
                false,
                true,
            ),
            MenuItem::Separator,
            item(
                command::LAST_TEXT,
                "Show last text".into(),
                false,
                has_text && idle,
            ),
            item(command::COPY_LAST, "Copy last text".into(), false, has_text),
            MenuItem::Separator,
            submenu("Microphone", microphone, self.microphone_items()),
            submenu("I speak", language, self.language_items()),
            submenu("Type my words", typing, self.choice_items(choices::TYPING)),
            MenuItem::Separator,
            item(command::SETTINGS, "Settings".into(), false, true),
            MenuItem::Separator,
            item(command::QUIT, "Quit Voxrilo".into(), false, true),
        ]
    }

    fn change_shortcut(&mut self, wanted: Shortcut) {
        let window = self.window.handle();
        self.dictate_key = None;
        match Registration::new(window, HOTKEY_DICTATE, wanted) {
            Ok(key) => {
                self.dictate_key = Some(key);
                self.shortcut = wanted;
                self.settings.shortcut = wanted.to_string();
                self.save_settings();
                drawn(self.tray.set_tip(&format!("Voxrilo ({wanted})")));
                self.tell(&format!("Press {wanted} to dictate"), "");
            }
            Err(_) => {
                self.dictate_key = Registration::new(window, HOTKEY_DICTATE, self.shortcut).ok();
                self.tell(
                    &format!("{wanted} is used by another app"),
                    "Choose another.",
                );
            }
        }
    }

    fn save_settings(&mut self) {
        if let Err(e) = self.settings.save(&self.settings_path) {
            self.message = format!("Settings could not be saved: {e}");
            let body = e.to_string();
            if self.panel.is_none() {
                self.notice("Settings could not be saved", &body);
            }
        }
        self.settings_read = modified(&self.settings_path);
    }

    /// Picks up edits made in a text editor. The shortcut
    /// applies after a restart.
    fn reload_settings(&mut self) {
        let changed = modified(&self.settings_path);
        if changed == self.settings_read || self.controller.state() != State::Idle {
            return;
        }
        self.settings_read = changed;
        match Settings::load(&self.settings_path) {
            Ok(settings) => {
                self.wanted_model = chosen_model(&settings);
                self.settings = settings;
                self.controller.set_activation(self.settings.activation);
                self.apply_look();
            }
            Err(e) => self.notice("The settings file was not applied", &e.to_string()),
        }
    }
}

/// Registers the user's shortcut, or the first free candidate. The flag tells
/// whether the user's own choice was unavailable.
fn register_shortcut(
    window: &HiddenWindow,
    wanted: &str,
) -> Result<(Shortcut, Registration, bool), Box<dyn Error>> {
    let register = |s: Shortcut| {
        Some((
            s,
            Registration::new(window.handle(), HOTKEY_DICTATE, s).ok()?,
        ))
    };
    if let Some((shortcut, key)) = Shortcut::parse(wanted).and_then(register) {
        return Ok((shortcut, key, false));
    }
    CANDIDATES
        .iter()
        .filter_map(|c| Shortcut::parse(c))
        .filter(|s| !s.types_a_character())
        .find_map(register)
        .map(|(shortcut, key)| (shortcut, key, !wanted.is_empty()))
        .ok_or_else(|| {
            "every default shortcut is taken; set `shortcut` in the settings file".into()
        })
}

fn item(id: u32, label: String, checked: bool, enabled: bool) -> MenuItem {
    MenuItem::Command {
        id,
        label,
        checked,
        enabled,
    }
}

/// Positions in `MODELS`.
const BALANCED: usize = 1;
const ACCURATE: usize = 2;

fn chosen_model(settings: &Settings) -> &'static Model {
    Model::by_id(&settings.model).unwrap_or(&MODELS[BALANCED])
}

fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

/// A drawing failure must not stop dictation, which works without the overlay.
fn drawn<E: std::fmt::Display>(result: Result<(), E>) {
    if let Err(e) = result {
        eprintln!("display: {e}");
    }
}

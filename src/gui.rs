use crate::{
    app_update::{self, Release},
    diagnostics::{self, ConnectionResult, Resource},
    net_repair::{self, Scope},
    vanguard::{self, ServiceState},
    voice_log, zapret_profile,
};
use eframe::egui::{
    self, Align, Atom, Button, Color32, FontData, FontFamily, FontId, Frame, Layout, RichText,
    Stroke, Ui, Vec2, vec2,
};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(12, 16, 23);
const PANEL: Color32 = Color32::from_rgb(22, 30, 40);
const SHELF: Color32 = Color32::from_rgb(17, 23, 33);
const LINE: Color32 = Color32::from_rgb(46, 60, 74);
const INK: Color32 = Color32::from_rgb(239, 246, 250);
const MUTED: Color32 = Color32::from_rgb(168, 186, 201);
const MINT: Color32 = Color32::from_rgb(104, 232, 198);
const TINT: Color32 = Color32::from_rgb(24, 56, 57);
const WARN: Color32 = Color32::from_rgb(255, 195, 141);

pub fn run(language: Option<&str>) -> io::Result<()> {
    let ru = language.map_or_else(crate::locale::is_russian, |lang| lang == "ru");
    eframe::run_native(
        "Riot Fix",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([820.0, 643.0])
                .with_min_inner_size([360.0, 420.0]),
            centered: true,
            ..Default::default()
        },
        Box::new(move |context| {
            configure(&context.egui_ctx);
            let mut app = App::new(ru);
            // Startup checks only Riot Fix metadata. It never runs a game diagnosis.
            app.refresh_release(&context.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| io::Error::other(error.to_string()))
}

fn configure(context: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(INK);
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.widgets.inactive.bg_fill = SHELF;
    visuals.widgets.inactive.weak_bg_fill = SHELF;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
    for state in [&mut visuals.widgets.hovered, &mut visuals.widgets.active] {
        state.bg_fill = Color32::from_rgb(34, 48, 61);
        state.weak_bg_fill = state.bg_fill;
        state.bg_stroke = Stroke::new(1.0_f32, MINT);
    }
    visuals.selection.bg_fill = TINT;
    visuals.selection.stroke = Stroke::new(1.5_f32, MINT);
    visuals.hyperlink_color = MINT;
    context.set_visuals(visuals);

    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let folder = PathBuf::from(root).join("Fonts");
    let mut fonts = egui::FontDefinitions::default();
    for (file, name, family) in [
        ("segoeui.ttf", "Segoe UI", FontFamily::Proportional),
        ("seguisb.ttf", "Display", FontFamily::Name("Display".into())),
        ("consola.ttf", "Consolas", FontFamily::Monospace),
    ] {
        let fallback = fonts.families[&FontFamily::Proportional].clone();
        let assigned = fonts.families.entry(family).or_insert(fallback);
        if let Ok(file) = std::fs::read(folder.join(file)) {
            fonts
                .font_data
                .insert(name.into(), FontData::from_owned(file).into());
            assigned.insert(0, name.into());
        }
    }
    context.set_fonts(fonts);
    context.style_mut(|style| {
        style.spacing.item_spacing = vec2(10.0, 8.0);
        style.spacing.button_padding = vec2(13.0, 8.0);
        style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    });
}

fn display(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, FontFamily::Name("Display".into())))
}

fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).size(14.5).color(MUTED)
}

fn panel(color: Color32, margin: i8) -> Frame {
    Frame::new()
        .fill(color)
        .stroke(Stroke::new(1.0_f32, LINE))
        .corner_radius(16)
        .inner_margin(margin)
}

// A distinct receiver for each operation. Only the matching receiver is consumed;
// no polling loop, timer or child process runs while the app is idle.
struct Job<T>(Receiver<T>);

impl<T: Send + 'static> Job<T> {
    fn start(ctx: &egui::Context, ru: bool, run: impl FnOnce() -> T + Send + 'static) -> Self {
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().spawn(move || {
            crate::locale::set_worker_language(ru);
            let _ = sender.send(run());
            ctx.request_repaint();
        });
        Self(receiver)
    }

    fn poll(&self, ctx: &egui::Context, failure: T) -> Option<T> {
        match self.0.try_recv() {
            Ok(value) => Some(value),
            Err(TryRecvError::Disconnected) => Some(failure),
            Err(TryRecvError::Empty) => {
                // Also wake up if the worker exits unexpectedly without sending.
                ctx.request_repaint_after(Duration::from_secs(1));
                None
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Topic {
    Connection,
    Voice,
    Vanguard,
}

impl Topic {
    const ALL: [Self; 3] = [Self::Connection, Self::Voice, Self::Vanguard];

    fn check(self) -> Report {
        match self {
            Self::Connection => Report::Connection(diagnostics::check_connection()),
            Self::Voice => Report::Voice(voice_log::summary().map_err(|error| error.kind())),
            Self::Vanguard => Report::Version(vanguard::local_version(), vanguard::service_state()),
        }
    }

    fn draw(self, painter: &egui::Painter, center: egui::Pos2, color: Color32) {
        let point = |x, y| center + vec2(x, y);
        let pen = Stroke::new(1.6_f32, color);
        match self {
            Self::Connection => {
                painter.circle_stroke(center, 8.0, pen);
                painter.line_segment([point(-8., 0.), point(8., 0.)], pen);
                painter.add(egui::Shape::ellipse_stroke(center, vec2(3.4, 8.0), pen));
            }
            Self::Voice => {
                for (i, h) in [2., 5., 8., 4., 1.5].into_iter().enumerate() {
                    let x = (i as f32 - 2.) * 3.8;
                    painter.line_segment([point(x, -h), point(x, h)], pen);
                }
            }
            Self::Vanguard => {
                let outline = [
                    (0., -8.),
                    (7., -5.),
                    (7., 1.),
                    (5., 5.),
                    (0., 8.),
                    (-5., 5.),
                    (-7., 1.),
                    (-7., -5.),
                ]
                .map(|(x, y)| point(x, y));
                painter.add(egui::Shape::closed_line(outline.to_vec(), pen));
                painter.line_segment([point(0., -4.), point(0., 4.)], pen);
            }
        }
    }
}

enum Report {
    Connection(ConnectionResult),
    Voice(Result<String, io::ErrorKind>),
    Version(Option<String>, ServiceState),
    Failed,
}

// The application updater is intentionally separate from all VALORANT results.
enum Update {
    Checking,
    Current,
    Available(Release),
    Downloading,
    Saved(PathBuf),
    Failed {
        downloading: bool,
        detail: Option<(bool, String)>,
    },
}

enum Step {
    Closed,
    Menu,
    Flush,
    Hosts(net_repair::Preview),
    Choose,
    Profile(zapret_profile::Preview),
    UndoHosts,
    UndoProfile,
    Done(Notice),
    Error(String),
    Van,
}

enum Notice {
    Dns,
    Network { refreshed: bool, undo: bool },
    Profile { undo: bool },
}

enum Finished {
    Folder(Option<PathBuf>),
    LocalPlan(zapret_profile::Preview),
    NetworkPlan(net_repair::Preview),
    Flushed,
    Hosts(net_repair::Receipt),
    RevertedHosts(bool),
    Profile(zapret_profile::Receipt),
    RevertedProfile,
}

fn show_path(ui: &mut Ui, path: &std::path::Path) {
    ui.add(
        egui::Label::new(RichText::new(path.to_string_lossy()).monospace().size(13.5))
            .wrap()
            .selectable(true),
    );
}

struct App {
    step: Step,
    repair_job: Option<Job<Result<Finished, String>>>,
    host_backups: Vec<net_repair::Receipt>,
    profile_backups: Vec<zapret_profile::Receipt>,
    folder: String,
    reveal_step: bool,

    ru: bool,
    topic: Topic,
    report: Option<Report>,
    diagnosis: Option<Job<Report>>,
    update: Update,
    release_job: Option<Job<Update>>,
    expanded: bool,
    link_failed: bool,
    copied: Option<Instant>,
}

impl App {
    fn new(ru: bool) -> Self {
        Self {
            ru,
            step: Step::Closed,
            repair_job: None,
            host_backups: Vec::new(),
            profile_backups: Vec::new(),
            folder: String::new(),
            reveal_step: false,
            topic: Topic::Connection,
            report: None,
            diagnosis: None,
            update: Update::Checking,
            release_job: None,
            expanded: false,
            link_failed: false,
            copied: None,
        }
    }

    fn t(&self, ru: &'static str, en: &'static str) -> &'static str {
        if self.ru { ru } else { en }
    }

    fn select(&mut self, topic: Topic) {
        if self.topic != topic && !self.busy() {
            self.step = Step::Closed;
            self.reveal_step = false;
            self.topic = topic;
            self.report = None;
            self.link_failed = false;
        }
    }

    fn diagnose(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        let topic = self.topic;
        if !matches!(self.step, Step::Van) {
            self.step = Step::Closed;
        }
        self.reveal_step = false;
        self.report = None;
        self.link_failed = false;
        self.diagnosis = Some(Job::start(ctx, self.ru, move || topic.check()));
    }

    fn refresh_release(&mut self, ctx: &egui::Context) {
        if self.release_job.is_some() {
            return;
        }
        self.update = Update::Checking;
        self.copied = None;
        let ru = self.ru;
        self.release_job = Some(Job::start(ctx, ru, move || match app_update::check() {
            Ok(Some(release)) => Update::Available(release),
            Ok(None) => Update::Current,
            Err(reason) => Update::Failed {
                downloading: false,
                detail: Some((ru, reason)),
            },
        }));
    }

    fn download_release(&mut self, ctx: &egui::Context) {
        let Update::Available(release) = &self.update else {
            return;
        };
        let release = release.clone();
        self.update = Update::Downloading;
        let ru = self.ru;
        self.release_job = Some(Job::start(
            ctx,
            self.ru,
            move || match app_update::download(&release) {
                Ok(path) => Update::Saved(path),
                Err(reason) => Update::Failed {
                    downloading: true,
                    detail: Some((ru, reason)),
                },
            },
        ));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(job) = &self.diagnosis
            && let Some(result) = job.poll(ctx, Report::Failed)
        {
            self.diagnosis = None;
            self.report = Some(result);
            if self.scope().is_some() {
                self.step = Step::Menu;
            }
        }
        if let Some(job) = &self.repair_job
            && let Some(result) = job.poll(
                ctx,
                Err(self
                    .t(
                        "Операция прервана. Проверь состояние перед повтором.",
                        "Operation interrupted. Check the current state before retrying.",
                    )
                    .to_owned()),
            )
        {
            self.accept_result(result);
        }
        let downloading = matches!(self.update, Update::Downloading);
        if let Some(job) = &self.release_job
            && let Some(result) = job.poll(
                ctx,
                Update::Failed {
                    downloading,
                    detail: None,
                },
            )
        {
            self.release_job = None;
            if matches!(result, Update::Available(_)) {
                self.expanded = true;
            }
            self.update = result;
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (mark, _) = ui.allocate_exact_size(Vec2::splat(40.0), egui::Sense::hover());
            ui.painter().rect_filled(mark, 12, TINT);
            let trace = [
                (-13., 1.),
                (-7., 1.),
                (-2., -9.),
                (4., 8.),
                (8., -1.),
                (13., -1.),
            ]
            .map(|(x, y)| mark.center() + vec2(x, y));
            ui.painter().add(egui::Shape::line(
                trace.to_vec(),
                Stroke::new(2.4_f32, MINT),
            ));
            ui.label(display("Riot Fix", 24.0));
            if ui.available_width() > 385. {
                ui.label(muted(
                    self.t(" /   Диагностика VALORANT", " /   VALORANT diagnostics"),
                ));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.busy(), |ui| {
                    ui.spacing_mut().button_padding.y = 5.;
                    let before = self.ru;
                    egui::ComboBox::from_id_salt("language")
                        .selected_text(display(self.t("Русский", "English"), 14.0))
                        .width(106.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.ru, true, "Русский");
                            ui.selectable_value(&mut self.ru, false, "English");
                        });
                    // Never relabel a localized log summary as another language.
                    if before != self.ru {
                        self.step = Step::Closed;
                        self.reveal_step = false;
                        if matches!(self.report, Some(Report::Voice(Ok(_)))) {
                            self.report = None;
                        }
                    }
                });
            });
        });
    }

    fn topics(&mut self, ui: &mut Ui) {
        let wide = ui.available_width() >= 610.0;
        let size = if wide {
            (ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.
        } else {
            ui.available_width()
        };
        let layout = if wide {
            Layout::left_to_right(Align::Center)
        } else {
            Layout::top_down(Align::Min)
        };
        let ready = !self.busy();
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 42.), layout, |ui| {
            if !ready {
                ui.disable();
            }
            for topic in Topic::ALL {
                let selected = self.topic == topic;
                let name = match topic {
                    Topic::Connection => self.t("Подключение", "Connection"),
                    Topic::Voice => self.t("Голосовой чат", "Voice chat"),
                    Topic::Vanguard => self.t("Запуск и Vanguard", "Launch & Vanguard"),
                };
                let color = if selected { MINT } else { MUTED };
                let id = ui.next_auto_id();
                let icon = Atom::custom(id, vec2(23., 18.));
                let button = Button::new((icon, display(name, 15.).color(color)))
                    .selected(selected)
                    .corner_radius(10)
                    .min_size(vec2(size, 43.));
                let item = button.atom_ui(ui);
                if let Some(rect) = item.rect(id) {
                    topic.draw(ui.painter(), rect.center() - vec2(2.5, 0.), color);
                }
                if item.response.clicked() {
                    self.select(topic);
                }
            }
        });
    }

    fn overview(&self) -> (&'static str, &'static str, Color32) {
        let t = |a, b| self.t(a, b);
        if self.diagnosis.is_some() {
            return (
                t("Идёт проверка…", "Checking…"),
                t(
                    "Настройки останутся без изменений.",
                    "No settings will be changed.",
                ),
                MUTED,
            );
        }
        match &self.report {
            None => match self.topic {
                Topic::Connection => (
                    t("Есть ли связь с Riot?", "Can you reach Riot?"),
                    t(
                        "Проверим, отвечает ли сервис настроек Riot Client.\nНастройки не меняем. Пинг в матче не измеряем.",
                        "Check whether the Riot Client configuration service responds.\nNo settings changes or in-game ping tests.",
                    ),
                    MUTED,
                ),
                Topic::Voice => (
                    t("Не слышно команду?", "Trouble with team voice?"),
                    t(
                        "Посмотрим, были ли ошибки микрофона и входа в чат в последнем журнале VALORANT. Сам журнал никуда не отправляется.",
                        "Look for microphone and chat connection errors in the latest VALORANT log. The log stays on your PC.",
                    ),
                    MUTED,
                ),
                Topic::Vanguard => (
                    t("Игра не запускается?", "Game won’t launch?"),
                    t(
                        "Если в Riot Client есть «Играть» и нет ошибки, ничего менять не нужно. Здесь можно проверить службу и версию файла без установки.",
                        "If Riot Client shows Play with no errors, no action is needed. You can check the service and local file version without installing anything.",
                    ),
                    MUTED,
                ),
            },
            Some(Report::Connection(ConnectionResult::Reachable)) => (
                t("Сервис Riot отвечает", "Riot service responded"),
                t(
                    "Попробуй войти в игру через Riot Client. Если ошибка осталась, проверь статус сервисов Riot в своём регионе.",
                    "Try signing in through Riot Client. If the problem persists, check Riot’s service status in your region.",
                ),
                MINT,
            ),
            Some(Report::Connection(ConnectionResult::HttpStatus(_))) => (
                t("Неожиданный ответ Riot", "Unexpected Riot response"),
                t(
                    "Проверь статус сервисов Riot и повтори проверку позже. По одному ответу нельзя судить о состоянии игры.",
                    "Check Riot’s service status and try again later. One response does not establish whether the game is working.",
                ),
                WARN,
            ),
            Some(Report::Connection(ConnectionResult::Unavailable)) => (
                t("Нет ответа от сервиса", "No response from the service"),
                t(
                    "Проверь подключение к интернету и статус сервисов Riot. Это не означает, что требуется обновление игры.",
                    "Check your internet connection and Riot’s service status. This result doesn’t mean you need a game update.",
                ),
                WARN,
            ),
            Some(Report::Voice(Ok(_))) => (
                t("Что записано в журнале", "What the log shows"),
                t(
                    "В игре открой «Настройки» / «Аудио» / «Голосовой чат» и включи «Кольцевую проверку».",
                    "In VALORANT, go to Settings / Audio / Voice Chat and turn on Loopback Test.",
                ),
                MUTED,
            ),
            Some(Report::Voice(Err(io::ErrorKind::NotFound))) => (
                t("Журнал не найден", "Log not found"),
                t(
                    "Открой VALORANT, попробуй войти в голосовой чат и проверь ещё раз.",
                    "Open VALORANT, try joining a voice channel and check again.",
                ),
                WARN,
            ),
            Some(Report::Voice(Err(_))) => (
                t("Журнал недоступен", "Couldn’t read the log"),
                t(
                    "Попробуй ещё раз после выхода из игры. Пока данных о голосовом чате нет.",
                    "Try again after closing the game. No voice information is available yet.",
                ),
                WARN,
            ),
            Some(Report::Version(Some(_), _)) => (
                t("Версия файла Vanguard", "Vanguard file version"),
                t(
                    "Это версия на твоём ПК. Нужна ли установка, определяет Riot Client. Riot Fix не скачивает и не устанавливает Vanguard.",
                    "This is the version on this PC. Riot Client decides if an update is required. Riot Fix never downloads or installs Vanguard.",
                ),
                MUTED,
            ),
            Some(Report::Version(None, _)) => (
                t("Версия не определена", "Version unknown"),
                t(
                    "Это не признак ошибки. Ориентируйся на сообщение в Riot Client. Если игра запускается, ничего менять не нужно.",
                    "This doesn’t imply a problem. Follow the prompts in Riot Client. If the game launches, no changes are needed.",
                ),
                MUTED,
            ),
            Some(Report::Failed) => (
                t("Проверка прервалась", "Check interrupted"),
                t(
                    "Попробуй запустить проверку ещё раз.",
                    "Try running the check again.",
                ),
                WARN,
            ),
        }
    }

    fn action(&self) -> &'static str {
        if self.report.is_some() {
            return self.t("Проверить ещё раз", "Check again");
        }
        match self.topic {
            Topic::Connection => self.t("Проверить связь", "Check connection"),
            Topic::Voice => self.t("Проверить журнал", "Check log"),
            Topic::Vanguard => self.t("Проверить Vanguard", "Check Vanguard"),
        }
    }

    fn link(&mut self, ui: &mut Ui, name: &'static str, resource: Resource) {
        let button = Button::new(display(format!("{name}  ↗"), 14.).color(MUTED))
            .frame_when_inactive(false)
            .corner_radius(8)
            .min_size(vec2(0., 37.));
        if ui.add(button).clicked() {
            crate::locale::set_worker_language(self.ru);
            self.link_failed = diagnostics::open_resource(resource).is_err();
        }
    }

    // Decorative, static topic badge. It never simulates telemetry or progress.
    fn emblem(&self, ui: &Ui, center: egui::Pos2) {
        let painter = ui.painter();
        let dim = Color32::from_rgb(44, 71, 79);
        let edge = Stroke::new(1.0_f32, dim);
        for row in -4i32..=4 {
            for column in -5i32..=5 {
                if row * row + column * column > 16 {
                    painter.circle_filled(
                        center + vec2(column as f32 * 15., row as f32 * 15.),
                        1.2,
                        dim,
                    );
                }
            }
        }
        painter.circle_stroke(center, 61., edge);
        painter.circle_stroke(center, 44., edge);
        painter.circle_filled(center, 30., TINT);
        painter.circle_stroke(
            center,
            30.,
            Stroke::new(1.0_f32, Color32::from_rgb(43, 101, 96)),
        );
        for (x, y) in [(0.8, -0.6), (-0.8, 0.6)] {
            let at = center + vec2(x, y) * 44.;
            painter.circle_filled(at, 5., TINT);
            painter.circle_filled(at, 2.5, MINT);
        }
        self.topic.draw(painter, center, MINT);
    }

    fn card(&mut self, ui: &mut Ui, compact: bool) {
        panel(PANEL, if compact { 16 } else { 24 }).show(ui, |ui| {
            let width = ui.available_width();
            if width >= 628. && !matches!(self.report, Some(Report::Voice(Ok(_)))) {
                ui.set_min_height(153.);
                self.emblem(ui, ui.max_rect().right_top() + vec2(-83., 76.));
                ui.set_width(width - 187.);
            }
            let (title, body, tone) = self.overview();
            let caption = match self.topic {
                Topic::Connection => "RIOT CLIENT  /  HTTPS",
                Topic::Voice => "VALORANT  /  SHOOTERGAME.LOG",
                Topic::Vanguard => "VANGUARD  /  WINDOWS",
            };
            ui.label(RichText::new(caption).monospace().size(12.).color(tone));
            ui.add_space(1.);
            ui.label(display(title, if compact { 23. } else { 29. }));
            match &self.report {
                Some(Report::Version(version, service)) => {
                    if let Some(version) = version {
                        ui.label(RichText::new(version).monospace().size(20.).color(MINT));
                    }
                    ui.label(muted(self.service_text(service)));
                }
                Some(Report::Connection(ConnectionResult::HttpStatus(code))) => {
                    ui.label(
                        RichText::new(format!("HTTP {code}"))
                            .monospace()
                            .color(WARN),
                    );
                }
                Some(Report::Voice(Ok(summary))) => {
                    Frame::new()
                        .fill(SHELF)
                        .corner_radius(9)
                        .inner_margin(12)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(RichText::new(summary.as_str()).size(14.))
                                    .selectable(true)
                                    .wrap(),
                            );
                        });
                }
                _ => {}
            }
            ui.add(egui::Label::new(muted(body)).wrap());
            ui.add_space(14.);
            ui.set_width(width);
            if !self.busy() {
                ui.horizontal_wrapped(|ui| {
                    let confirming = match &self.step {
                        Step::Flush | Step::UndoHosts | Step::UndoProfile => true,
                        Step::Hosts(plan) => plan.count > 0,
                        Step::Profile(plan) => plan.count > 0,
                        _ => false,
                    };
                    let button = Button::new(display(self.action(), 15.5).color(if confirming {
                        INK
                    } else {
                        BG
                    }))
                    .min_size(vec2(181., 43.))
                    .fill(if confirming { SHELF } else { MINT })
                    .corner_radius(10);
                    let response = ui.add(button);
                    if response.hovered() || response.has_focus() {
                        ui.painter().rect_stroke(
                            response.rect.expand(3.),
                            12,
                            Stroke::new(1.5_f32, MINT),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if response.clicked() {
                        self.diagnose(ui.ctx());
                    }
                    let (label, resource) = match self.topic {
                        Topic::Connection => {
                            (self.t("Статус Riot", "Riot status"), Resource::RiotStatus)
                        }
                        Topic::Voice => {
                            (self.t("Помощь с чатом", "Voice help"), Resource::RiotVoice)
                        }
                        Topic::Vanguard => {
                            (self.t("Справка Riot", "Riot help"), Resource::RiotVanguard)
                        }
                    };
                    if self.topic != Topic::Vanguard {
                        self.link(ui, label, resource);
                    }
                    if matches!(self.report, Some(Report::Connection(_))) {
                        self.link(
                            ui,
                            self.t("Инструкция Riot", "Riot repair guide"),
                            Resource::RiotRepair,
                        );
                    }
                });
            }
        });
    }

    fn open_tools(&mut self, step: Step) {
        if self.busy() {
            return;
        }
        self.reveal_step = !matches!(step, Step::Closed);
        self.step = step;
        self.link_failed = false;
    }

    fn busy(&self) -> bool {
        self.diagnosis.is_some() || self.repair_job.is_some()
    }

    // Only the explicit preview/confirmation controls below can start a repair.
    // Preview tokens, paths, receipts and the GitHub updater never share a worker.
    fn start_repair(
        &mut self,
        ctx: &egui::Context,
        task: impl FnOnce() -> Result<Finished, String> + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        self.step = Step::Menu;
        self.repair_job = Some(Job::start(ctx, self.ru, task));
    }

    fn accept_result(&mut self, outcome: Result<Finished, String>) {
        self.repair_job = None;
        self.step = match outcome {
            Err(error) => Step::Error(error),
            Ok(Finished::NetworkPlan(plan)) if self.scope() == Some(plan.scope) => {
                Step::Hosts(plan)
            }
            Ok(Finished::LocalPlan(plan)) if self.topic == Topic::Connection => Step::Profile(plan),
            Ok(Finished::Folder(Some(path))) => {
                if let Some(path) = path.to_str() {
                    self.folder = path.to_owned();
                    Step::Choose
                } else {
                    Step::Error(
                        self.t(
                            "Не удалось прочитать путь к папке.",
                            "Couldn’t read this folder path.",
                        )
                        .to_owned(),
                    )
                }
            }
            Ok(Finished::Folder(None)) => Step::Choose,
            Ok(Finished::Flushed) => {
                self.report = None;
                Step::Done(Notice::Dns)
            }
            Ok(Finished::Hosts(receipt)) => {
                self.report = None;
                let refreshed = receipt.dns_flushed;
                self.host_backups.push(receipt);
                Step::Done(Notice::Network {
                    refreshed,
                    undo: false,
                })
            }
            Ok(Finished::RevertedHosts(refreshed)) => {
                self.report = None;
                self.host_backups.pop();
                Step::Done(Notice::Network {
                    refreshed,
                    undo: true,
                })
            }
            Ok(Finished::Profile(receipt)) => {
                self.report = None;
                self.profile_backups.push(receipt);
                Step::Done(Notice::Profile { undo: false })
            }
            Ok(Finished::RevertedProfile) => {
                self.report = None;
                self.profile_backups.pop();
                Step::Done(Notice::Profile { undo: true })
            }
            _ => Step::Menu,
        };
        self.reveal_step = true;
    }

    fn scope(&self) -> Option<Scope> {
        match self.topic {
            Topic::Connection => Some(Scope::Connection),
            Topic::Voice => Some(Scope::Voice),
            Topic::Vanguard => None,
        }
    }

    fn confirm(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        let current = self.scope();
        match &self.step {
            Step::Flush if current.is_some() => {
                self.start_repair(ctx, || net_repair::flush_dns().map(|()| Finished::Flushed));
            }
            Step::Hosts(plan) if current == Some(plan.scope) && plan.count != 0 => {
                let plan = plan.clone();
                self.start_repair(ctx, move || net_repair::apply(&plan).map(Finished::Hosts));
            }
            Step::Profile(plan) if current == Some(Scope::Connection) && plan.count != 0 => {
                let plan = plan.clone();
                self.start_repair(ctx, move || {
                    zapret_profile::apply(&plan).map(Finished::Profile)
                });
            }
            Step::UndoHosts => {
                if let Some(receipt) = self.host_backups.last().cloned()
                    && Some(receipt.scope) == current
                {
                    self.start_repair(ctx, move || {
                        net_repair::undo(&receipt).map(Finished::RevertedHosts)
                    });
                }
            }
            Step::UndoProfile if current == Some(Scope::Connection) => {
                if let Some(receipt) = self.profile_backups.last().cloned() {
                    self.start_repair(ctx, move || {
                        zapret_profile::undo(&receipt).map(|()| Finished::RevertedProfile)
                    });
                }
            }
            _ => {}
        }
    }

    fn service_text(&self, service: &ServiceState) -> &'static str {
        match service {
            ServiceState::Running => self.t("Служба vgc запущена. Это не проверка входа в игру.", "The vgc service is running. This does not test sign-in."),
            ServiceState::Stopped => self.t("Служба vgc остановлена. Она может запускаться по запросу; сам по себе этот статус не означает ошибку.", "The vgc service is stopped. It can start on demand; this alone does not establish a fault."),
            ServiceState::Paused => self.t("Служба vgc приостановлена. Этот статус не определяет, требуется ли обновление.", "The vgc service is paused. This status does not indicate whether an update is needed."),
            ServiceState::Transitional => self.t("Служба vgc меняет состояние. Проверь ещё раз позже.", "The vgc service is changing state. Check again later."),
            ServiceState::Missing => self.t("Служба vgc не найдена. Если игра не запускается, следуй подсказкам Riot Client.", "The vgc service was not found. If the game won’t start, follow Riot Client’s prompts."),
            ServiceState::Unavailable => self.t("Статус службы vgc недоступен. Это не признак устаревшей версии.", "The vgc service status is unavailable. This does not mean an update is needed."),
        }
    }

    fn launch_help(&mut self, ui: &mut Ui) {
        let ru = self.ru;
        let t = move |a, b| if ru { a } else { b };
        let expanded = matches!(self.step, Step::Van);
        let title = if expanded {
            t("VAN 5001   −", "VAN 5001   −")
        } else {
            t("Вижу ошибку VAN 5001   +", "I see VAN 5001   +")
        };
        let response = ui.add_enabled(
            !self.busy(),
            Button::new(display(title, 15.).color(MINT)).min_size(vec2(ui.available_width(), 39.)),
        );
        if self.reveal_step {
            response.scroll_to_me(Some(Align::TOP));
            self.reveal_step = false;
        }
        if response.clicked() {
            self.open_tools(if expanded { Step::Closed } else { Step::Van });
        }
        if expanded {
            ui.label(muted(t(
                "Только для полного кода VAN 5001. Возможен сбой подключения или запуска Vanguard. Закрой VALORANT и выйди из Riot Client через значок в трее. Проверь интернет, затем открой клиент и игру снова. Если код повторяется, открой инструкцию Riot.",
                "Only for the full VAN 5001 code. This may indicate a connection or Vanguard initialization issue. Close VALORANT and exit Riot Client from the system tray. Check your connection, then reopen the client and game. If the code returns, use Riot’s guide.",
            )));
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !self.busy(),
                        Button::new(t("Проверить связь с Riot", "Check Riot connection")),
                    )
                    .clicked()
                {
                    self.select(Topic::Connection);
                    self.diagnose(ui.ctx());
                }
                self.link(
                    ui,
                    t("Инструкция VAN 5001", "VAN 5001 guide"),
                    Resource::RiotVan5001,
                );
            });
            ui.separator();
        }
        ui.label(muted(t(
            "Файлы игры: Riot Client / профиль / Настройки / VALORANT / Исправить. Для другого кода выбери его префикс ниже.",
            "Game files: Riot Client / profile / Settings / VALORANT / Repair. For a different code, choose its prefix below.",
        )));
        ui.horizontal_wrapped(|ui| {
            self.link(ui, t("Ремонт игры", "Game repair"), Resource::RiotRepair);
            self.link(ui, t("Коды VAL", "VAL codes"), Resource::RiotVal);
            self.link(ui, t("Коды VAN", "VAN codes"), Resource::RiotVanguard);
        });
    }

    fn confirmation(&mut self, ui: &mut Ui, label: &'static str) {
        ui.label(muted(self.t(
            "Перед применением закрой игру и Riot Client.",
            "Close the game and Riot Client before applying changes.",
        )));
        ui.horizontal_wrapped(|ui| {
            let yes = Button::new(display(label, 15.).color(BG))
                .fill(MINT)
                .corner_radius(8)
                .min_size(vec2(100., 39.));
            if ui.add(yes).clicked() {
                self.confirm(ui.ctx());
            }
            if ui.button(self.t("Отмена", "Cancel")).clicked() {
                self.open_tools(Step::Menu);
            }
        });
    }

    fn backup_rows(&mut self, ui: &mut Ui) {
        let ru = self.ru;
        let t = move |a, b| if ru { a } else { b };
        if let Some(receipt) = self.host_backups.last() {
            ui.separator();
            let voice = receipt.scope == Scope::Voice;
            ui.label(display(
                if voice {
                    t("Копия hosts • голос", "Hosts backup • voice")
                } else {
                    t("Копия hosts • подключение", "Hosts backup • connection")
                },
                15.,
            ));
            show_path(ui, &receipt.backup);
            if Some(receipt.scope) == self.scope() {
                if ui
                    .button(t("Откатить hosts…", "Undo hosts change…"))
                    .clicked()
                {
                    self.open_tools(Step::UndoHosts);
                }
            } else {
                ui.label(muted(if voice {
                    t(
                        "Последняя правка в разделе «Голосовой чат». Откат доступен там.",
                        "Your last hosts edit was for Voice chat. Undo it in that tab.",
                    )
                } else {
                    t(
                        "Последняя правка в разделе «Подключение». Откат доступен там.",
                        "Your last hosts edit was for Connection. Undo it in that tab.",
                    )
                }));
            }
        }
        if self.topic == Topic::Connection
            && let Some(receipt) = self.profile_backups.last()
        {
            ui.separator();
            ui.label(display(t("Копия списка Zapret", "Zapret list backup"), 15.));
            show_path(ui, &receipt.backup);
            if ui
                .button(t("Откатить список…", "Undo list change…"))
                .clicked()
            {
                self.open_tools(Step::UndoProfile);
            }
        }
    }

    fn repair_content(&mut self, ui: &mut Ui, scope: Scope) {
        let ru = self.ru;
        let t = move |a, b| if ru { a } else { b };
        let voice = scope == Scope::Voice;
        match &self.step {
            Step::Flush => {
                ui.label(muted(t(
                    "Очистим кэш DNS для всей Windows. Это может помочь при устаревших адресах. DNS-серверы и файлы не изменятся. Кэш заполнится заново; Windows может запросить права администратора.",
                    "Clear the Windows-wide DNS cache to remove stale addresses. DNS servers and files stay unchanged. The cache refills automatically. Windows may request administrator permission.",
                )));
                self.confirmation(ui, t("Очистить кэш DNS", "Clear DNS cache"));
            }
            Step::Hosts(plan) => {
                if plan.count == 0 {
                    ui.label(muted(if voice {
                        t(
                            "В hosts нет старого адреса чата от Riot Fix.",
                            "No old Riot Fix voice entry found in hosts.",
                        )
                    } else {
                        t(
                            "В hosts нет старых сетевых записей Riot Fix.",
                            "No old Riot Fix network entries found in hosts.",
                        )
                    }));
                } else {
                    ui.label(display(
                        format!(
                            "{}: {}",
                            t("Строк к удалению из hosts", "Hosts entries to remove"),
                            plan.count
                        ),
                        16.,
                    ));
                    ui.label(muted(if voice {
                        t("Удалим только старые записи Riot Fix для голоса. Адреса самой игры не изменятся.", "Remove only Riot Fix’s old voice entries. Other game mappings stay unchanged.")
                    } else {
                        t("Удалим только отмеченные старые сетевые записи Riot Fix. Записи чата не изменятся.", "Remove only Riot Fix’s old marked network entries. Voice entries stay unchanged.")
                    }));
                }
                if plan.manual_conflict {
                    ui.label(
                        RichText::new(t(
                            "Останутся ручные записи. Они могут влиять на подключение.",
                            "Manual mappings will remain and may affect the connection.",
                        ))
                        .color(WARN),
                    );
                }
                if plan.count > 0 {
                    ui.label(muted(t(
                        "Сначала сохраним копию, затем обновим hosts и попробуем очистить кэш DNS. Понадобятся права администратора. Откат доступен до закрытия окна.",
                        "A backup will be saved before editing hosts and attempting to clear the DNS cache. Requires administrator permission. Undo is available in this session.",
                    )));
                    self.confirmation(ui, t("Удалить эти записи", "Remove these entries"));
                } else if ui.button(t("Назад", "Back")).clicked() {
                    self.open_tools(Step::Menu);
                }
            }
            Step::Choose => {
                ui.label(muted(t(
                    "Укажи папку своей установки Zapret, где находится каталог lists. На этом шаге файлы не изменятся.",
                    "Select your Zapret installation folder containing the lists directory. This step doesn’t change any files.",
                )));
                ui.add(
                    egui::TextEdit::singleline(&mut self.folder)
                        .desired_width(f32::INFINITY)
                        .hint_text(r"C:\Zapret"),
                );
                ui.horizontal_wrapped(|ui| {
                    if ui.button(t("Выбрать папку…", "Browse…")).clicked() {
                        self.start_repair(ui.ctx(), move || {
                            diagnostics::pick_folder()
                                .map(Finished::Folder)
                                .map_err(|_| {
                                    t(
                                        "Не удалось открыть выбор папки. Вставь путь вручную.",
                                        "Couldn’t open the folder picker. Paste the path instead.",
                                    )
                                    .to_owned()
                                })
                        });
                    }
                    let dir = self.folder.trim().trim_matches('"');
                    if ui
                        .add_enabled(
                            !dir.is_empty(),
                            Button::new(t("Проверить список", "Inspect list")),
                        )
                        .clicked()
                    {
                        let path = PathBuf::from(dir);
                        self.start_repair(ui.ctx(), move || {
                            zapret_profile::preview(&path).map(Finished::LocalPlan)
                        });
                    }
                    if ui.button(t("Назад", "Back")).clicked() {
                        self.open_tools(Step::Menu);
                    }
                });
            }
            Step::Profile(plan) => {
                show_path(ui, &plan.path);
                if plan.count == 0 {
                    ui.label(muted(t(
                        "Отдельных строк Riot в исключениях нет. Ничего менять не нужно. Это не проверка запущенного профиля.",
                        "No exact Riot exclusions found. No changes are needed here. This does not check the running profile.",
                    )));
                } else {
                    ui.label(display(
                        format!(
                            "{}: {}",
                            t("Строк к удалению", "Entries to remove"),
                            plan.count
                        ),
                        16.,
                    ));
                    ui.label(muted(t(
                        "Удалим из исключений только отдельные строки riotgames.com и riotcdn.net. Профиль сможет обрабатывать эти подключения. Копия сохранится рядом, откат доступен до закрытия окна. Это не проверка запущенного профиля.",
                        "Only standalone riotgames.com and riotcdn.net entries will be removed from exclusions so this profile can handle those connections. A backup is saved alongside the list. Undo is available in this session. This does not check the running profile.",
                    )));
                    self.confirmation(ui, t("Изменить список", "Update list"));
                }
                if ui
                    .button(t("Другая папка", "Choose another folder"))
                    .clicked()
                {
                    self.open_tools(Step::Choose);
                }
            }
            Step::UndoHosts => {
                ui.label(muted(t(
                    "Вернуть последнюю копию hosts и обновить кэш DNS? Нужны права администратора. Если после правки файл изменился, откат остановится.",
                    "Restore the last hosts backup and refresh the DNS cache? Requires administrator permission. Undo stops if the file changed afterwards.",
                )));
                if let Some(receipt) = self.host_backups.last() {
                    show_path(ui, &receipt.backup);
                }
                self.confirmation(ui, t("Восстановить hosts", "Restore hosts"));
            }
            Step::UndoProfile => {
                ui.label(muted(t(
                    "Восстановить предыдущий список Zapret? Если после правки файл изменился, откат остановится.",
                    "Restore the previous Zapret list? Undo stops if the file changed afterwards.",
                )));
                if let Some(receipt) = self.profile_backups.last() {
                    show_path(ui, &receipt.path);
                }
                self.confirmation(ui, t("Вернуть список", "Restore list"));
            }
            Step::Done(notice) => {
                let status = match notice {
                    Notice::Dns => t(
                        "Кэш DNS очищен. Теперь повтори проверку.",
                        "DNS cache cleared. Run the check again.",
                    ),
                    Notice::Network { undo: false, .. } => t(
                        "Указанные записи удалены из hosts.",
                        "Selected entries removed from hosts.",
                    ),
                    Notice::Network { undo: true, .. } => t(
                        "Предыдущий hosts восстановлен.",
                        "Previous hosts file restored.",
                    ),
                    Notice::Profile { undo: false } => t(
                        "Список исключений изменён. Перезапусти выбранный профиль вручную и проверь вход в игру.",
                        "Exclusions updated. Restart the selected profile manually and test sign-in.",
                    ),
                    Notice::Profile { undo: true } => t(
                        "Список восстановлен. Перезапусти выбранный профиль вручную.",
                        "List restored. Restart the selected profile manually.",
                    ),
                };
                ui.label(display(status, 16.).color(MINT));
                if let Notice::Network { refreshed, .. } = notice {
                    ui.label(if *refreshed {
                        muted(t("Кэш DNS очищен.", "DNS cache cleared."))
                    } else {
                        RichText::new(t(
                            "Кэш DNS не очищен. Изменение файла сохранилось.",
                            "DNS cache wasn’t cleared. The file edit was saved.",
                        ))
                        .color(WARN)
                    });
                    ui.label(muted(if voice {
                        t(
                            "Слышимость проверь в самой игре.",
                            "Test voice chat in the game.",
                        )
                    } else {
                        t(
                            "Теперь проверь вход в игру.",
                            "Now test sign-in in the game.",
                        )
                    }));
                }
                self.backup_rows(ui);
                if ui.button(t("Другие действия", "More options")).clicked() {
                    self.open_tools(Step::Menu);
                }
            }
            Step::Error(reason) => {
                ui.label(RichText::new(reason.as_str()).color(WARN));
                self.backup_rows(ui);
                if ui
                    .button(t("К списку действий", "Back to options"))
                    .clicked()
                {
                    self.open_tools(Step::Menu);
                }
            }
            _ => {
                if voice {
                    ui.label(muted(t(
                        "Не слышишь себя в кольцевой проверке? Проверь устройство ввода и доступ к микрофону в Windows.",
                        "Can’t hear yourself in Loopback Test? Check Windows audio input and microphone permissions.",
                    )));
                    ui.horizontal_wrapped(|ui| {
                        self.link(
                            ui,
                            t("Звук Windows", "Windows sound"),
                            Resource::SoundSettings,
                        );
                        self.link(
                            ui,
                            t("Доступ к микрофону", "Microphone access"),
                            Resource::MicSettings,
                        );
                    });
                    ui.separator();
                    ui.label(muted(t(
                        "Если не удаётся войти в чат, проверь старый адрес голоса от Riot Fix в hosts. Без замены адресов игры.",
                        "Can’t join voice? Look for an old Riot Fix voice override in hosts. Other game addresses won’t be changed.",
                    )));
                } else {
                    ui.label(muted(t(
                        "Используешь Zapret? Сначала проверь его список. Если раньше применял Riot Fix, проверь старые записи в hosts.",
                        "Using Zapret? Check its list first. If you applied Riot Fix before, check for old hosts entries.",
                    )));
                }
                ui.horizontal_wrapped(|ui| {
                    if !voice
                        && ui
                            .button(t("Проверить Zapret…", "Inspect Zapret…"))
                            .clicked()
                    {
                        self.open_tools(Step::Choose);
                    }
                    if ui
                        .button(if voice {
                            t("Проверить адрес чата", "Check voice override")
                        } else {
                            t("Проверить hosts", "Inspect hosts")
                        })
                        .clicked()
                    {
                        self.start_repair(ui.ctx(), move || {
                            net_repair::preview(scope).map(Finished::NetworkPlan)
                        });
                    }
                    if ui
                        .button(t("Очистить кэш DNS…", "Clear DNS cache…"))
                        .clicked()
                    {
                        self.open_tools(Step::Flush);
                    }
                });
                self.backup_rows(ui);
            }
        }
    }

    fn repair_panel(&mut self, ui: &mut Ui, compact: bool) {
        panel(SHELF, if compact { 13 } else { 16 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(scope) = self.scope() else {
                self.launch_help(ui);
                return;
            };
            let open = !matches!(self.step, Step::Closed);
            let name = match scope {
                Scope::Connection => self.t("Ремонт сети", "Network repairs"),
                Scope::Voice => self.t("Проблемы с голосом", "Voice troubleshooting"),
            };
            let badge = if self.repair_job.is_some() {
                self.t("Идёт операция…", "Working…")
            } else if scope == Scope::Voice {
                self.t(
                    "Микрофон, адрес чата, DNS",
                    "Microphone, voice address, DNS",
                )
            } else {
                "Zapret, hosts, DNS"
            };
            let mut toggle = Button::new(display(name, 16.).color(if open { MINT } else { INK }))
                .frame_when_inactive(false)
                .corner_radius(9);
            let compact = compact || ui.available_width() < 565.;
            if !compact {
                toggle = toggle.right_text(muted(badge));
            }
            toggle = toggle
                .right_text(display(if open { "−" } else { "+" }, 20.).color(MUTED))
                .min_size(vec2(ui.available_width(), 35.));
            let response = ui.add_enabled(!self.busy(), toggle);
            if self.reveal_step {
                response.scroll_to_me(Some(Align::TOP));
                self.reveal_step = false;
            }
            if response.clicked() {
                self.open_tools(if open { Step::Closed } else { Step::Menu });
            }
            if compact {
                ui.label(muted(badge));
            }
            if self.repair_job.is_some() {
                ui.label(muted(self.t(
                    "Не закрывай Riot Fix до завершения операции. Если Windows запросит подтверждение, проверь действие.",
                    "Keep Riot Fix open until this finishes. If Windows asks, review the request.",
                )));
            } else if open && self.diagnosis.is_none() {
                ui.separator();
                self.repair_content(ui, scope);
            }
        });
    }

    fn update_panel(&mut self, ui: &mut Ui, compact: bool) {
        let t = |a, b| if self.ru { a } else { b };
        let caption = match &self.update {
            Update::Checking => t("Проверяем GitHub…", "Checking GitHub…").into(),
            Update::Current => t("Обновлений нет", "Up to date").into(),
            Update::Available(r) => format!("{} v{}", t("Доступна", "Available"), r.version),
            Update::Downloading => t("Скачиваем Riot Fix…", "Downloading Riot Fix…").into(),
            Update::Saved(_) => t("Файл сохранён", "File saved").into(),
            Update::Failed {
                downloading: false, ..
            } => t("Нет данных о версии", "Version check unavailable").into(),
            Update::Failed {
                downloading: true, ..
            } => t("Файл не получен", "Download failed").into(),
        };
        let attention = matches!(&self.update, Update::Available(_) | Update::Saved(_));
        panel(SHELF, 14).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let label = format!("{}  v{}", self.t("Обновления Riot Fix","Riot Fix updates"), app_update::CURRENT);
            let indicator = if self.expanded { "−" } else { "+" };
            let compact = compact || ui.available_width() < 575. || caption.len()>39;
            let mut button = Button::new(display(label, 15.)).frame_when_inactive(false).corner_radius(9);
            let summary = display(caption, 14.).color(if attention { MINT } else { MUTED });
            if !compact {
                button = button.right_text(summary.clone());
            }
            button = button.right_text(display(indicator, 19.).color(MUTED)).min_size(vec2(ui.available_width(), 34.));
            let response = ui.add(button);
            if response.clicked() {
                self.expanded = !self.expanded;
                if self.expanded {response.scroll_to_me(Some(Align::TOP));}
                self.link_failed = false;
            }
            if compact {
                ui.label(summary);
            }
            if !self.expanded {
                return;
            }
            ui.separator();
            ui.label(muted(self.t(
                "При запуске проверяем в GitHub Releases только версию Riot Fix, не игры и не Vanguard.",
                "At launch we check GitHub Releases for Riot Fix only, not the game or Vanguard.",
            )));
            if let Update::Saved(path) = &self.update {
                ui.label(if self.repair_job.is_some() {
                    self.t("Прежде чем обновлять Riot Fix, дождись окончания операции.", "Wait for the current operation to finish before updating Riot Fix.")
                } else {
                    self.t(
                    "SHA-256 совпал с данными GitHub. Подпись издателя не проверялась. Закрой Riot Fix и запусти этот файл:",
                    "SHA-256 matched GitHub’s metadata. Publisher signature not checked. Close Riot Fix and run this file:",
                    )
                });
                ui.add(egui::Label::new(RichText::new(path.to_string_lossy()).monospace()).selectable(true).wrap());
            }
            if let Update::Failed { downloading, detail } = &self.update {
                ui.label(RichText::new(if let Some((ru, reason)) = detail && *ru == self.ru {reason.as_str()} else if *downloading {
                    self.t("Не удалось скачать или проверить файл. Текущая версия не менялась.", "Could not download or verify the file. The current version is unchanged.")
                } else {
                    self.t("Проверить версию не удалось. Диагностика игры доступна.", "Version check failed. Game diagnostics remain available.")
                }).color(WARN));
            }
            ui.horizontal_wrapped(|ui| {
                match &self.update {
                    Update::Checking | Update::Downloading => {}
                    Update::Available(release) => {
                        let mb = release.bytes as f64 / 1_048_576.;
                        let label = format!("{}  ·  {:.1} {}", self.t("Скачать Riot Fix", "Download Riot Fix"), mb, self.t("МБ", "MB"));
                        if ui.button(label).clicked() {
                            self.download_release(ui.ctx());
                        }
                    }
                    Update::Current | Update::Failed { .. } => {
                        if ui.button(self.t("Проверить версию", "Check version")).clicked() {
                            self.refresh_release(ui.ctx());
                        }
                    }
                    Update::Saved(path) => {
                        let done = self.copied.is_some_and(|time| time.elapsed() < Duration::from_secs(2));
                        let label = if done { self.t("Путь скопирован", "Path copied") } else { self.t("Копировать путь", "Copy path") };
                        if ui.button(label).clicked() {
                            ui.ctx().copy_text(path.to_string_lossy().to_string());
                            self.copied = Some(Instant::now());
                            ui.ctx().request_repaint_after(Duration::from_secs(2));
                        }
                    }
                }
                self.link(ui, "GitHub Releases", Resource::AppReleases);
            });
        });
    }

    fn render(&mut self, context: &egui::Context) {
        // Keep the receiver alive through UAC and the final readback. A pending
        // result can contain the only in-session undo receipt for a file edit.
        if self.repair_job.is_some() && context.input(|i| i.viewport().close_requested()) {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.reveal_step = true;
        }
        self.poll(context);
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG))
            .show(context, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let width = ui.available_width();
                        let margin =
                            ((width - 804.) / 2.).clamp(if width < 550. { 14. } else { 28. }, 125.);
                        let compact = width < 570.;
                        Frame::new()
                            .inner_margin(egui::Margin::symmetric(
                                margin as i8,
                                if compact { 16 } else { 23 },
                            ))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                self.header(ui);
                                ui.add_space(if compact { 9. } else { 15. });
                                ui.label(display(
                                    self.t("С чем нужна помощь?", "What do you need help with?"),
                                    if compact { 21. } else { 25. },
                                ));
                                ui.add_space(3.);
                                self.topics(ui);
                                ui.add_space(6.);
                                self.card(ui, compact);
                                ui.add_space(6.);
                                let topic = self.topic;
                                self.repair_panel(ui, compact);
                                if self.topic != topic {
                                    ui.scroll_to_rect(ui.min_rect(), Some(Align::TOP));
                                }
                                ui.add_space(6.);
                                self.update_panel(ui, compact);
                                if self.link_failed {
                                    ui.label(
                                        RichText::new(self.t(
                                            "Не удалось открыть выбранную страницу или настройки.",
                                            "Couldn’t open the page or settings.",
                                        ))
                                        .color(WARN),
                                    );
                                }
                                // Keep keyboard focus visible even at minimum window height.
                                if let Some(id) = ui.memory(|memory| memory.focused())
                                    && let Some(control) = ui.ctx().read_response(id)
                                    && control.layer_id == ui.layer_id()
                                    && control.gained_focus()
                                {
                                    control.scroll_to_me(None);
                                }
                            });
                    });
            });
    }
}

impl eframe::App for App {
    fn update(&mut self, context: &egui::Context, _: &mut eframe::Frame) {
        self.render(context);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_topics_discards_pending_confirmation_and_van_help_is_passive() {
        let mut app = App::new(true);
        app.open_tools(Step::Flush);
        app.select(Topic::Vanguard);
        assert!(matches!(app.step, Step::Closed));
        app.open_tools(Step::Van);
        assert!(matches!(app.step, Step::Van));
        assert!(app.scope().is_none() && !app.busy() && app.release_job.is_none());
        app.select(Topic::Voice);
        assert!(matches!(app.step, Step::Closed) && !app.reveal_step);
    }

    #[test]
    fn pending_repair_prevents_close_and_overlapping_actions_until_receipt_arrives() {
        let mut app = App::new(false);
        let ctx = egui::Context::default();
        configure(&ctx);
        let (sender, receiver) = mpsc::channel();
        app.repair_job = Some(Job(receiver));
        app.report = Some(Report::Connection(ConnectionResult::Reachable));
        app.select(Topic::Voice);
        app.open_tools(Step::Choose);
        assert!(app.topic == Topic::Connection && matches!(app.step, Step::Closed));
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let out = ctx.run(input, |ctx| app.render(ctx));
        assert!(
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::ViewportCommand::CancelClose))
        );
        assert!(app.busy() && app.diagnosis.is_none());
        assert!(sender.send(Ok(Finished::Flushed)).is_ok());
        app.poll(&ctx);
        assert!(!app.busy() && app.report.is_none());
        assert!(matches!(app.step, Step::Done(Notice::Dns)));
    }

    #[test]
    fn lost_repair_job_releases_ui_without_claiming_success() {
        let mut app = App::new(false);
        app.update = Update::Current;
        let (sender, receiver) = mpsc::channel();
        app.repair_job = Some(Job(receiver));
        drop(sender);
        app.poll(&egui::Context::default());
        assert!(matches!(app.step, Step::Error(_)) && !app.busy());
        assert!(matches!(app.update, Update::Current));
    }

    #[test]
    fn changing_topic_discards_old_result_without_starting_an_action() {
        let mut app = App::new(true);
        assert!(app.report.is_none() && app.diagnosis.is_none());
        app.update = Update::Current;
        app.report = Some(Report::Connection(ConnectionResult::Reachable));
        app.select(Topic::Vanguard);
        assert!(app.report.is_none() && app.diagnosis.is_none());
        assert!(matches!(app.update, Update::Current));
        app.report = Some(Report::Version(None, ServiceState::Unavailable));
        assert_eq!(app.overview().0, "Версия не определена");
        app.select(Topic::Voice);
        assert!(app.report.is_none() && app.diagnosis.is_none());
    }

    #[test]
    fn lost_update_job_cannot_change_or_block_a_diagnosis() {
        let mut app = App::new(false);
        let (sender, receiver) = mpsc::channel();
        app.release_job = Some(Job(receiver));
        drop(sender);
        app.report = Some(Report::Connection(ConnectionResult::HttpStatus(429)));
        app.poll(&egui::Context::default());
        assert!(app.release_job.is_none());
        assert!(matches!(
            app.update,
            Update::Failed {
                downloading: false,
                ..
            }
        ));
        assert!(matches!(
            app.report,
            Some(Report::Connection(ConnectionResult::HttpStatus(429)))
        ));
    }

    #[test]
    fn keyboard_can_switch_topic_without_running_a_check() {
        for width in [360., 820.] {
            let mut app = App::new(true);
            let ctx = egui::Context::default();
            configure(&ctx);
            let mut frame = |key: Option<egui::Key>| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(width, 640.),
                    )),
                    events: key
                        .into_iter()
                        .map(|key| egui::Event::Key {
                            key,
                            physical_key: Some(key),
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        })
                        .collect(),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.topics(ui));
                });
            };

            frame(None);
            // Connection, then voice. Use only the topic strip to avoid platform-specific scroll bar focus.
            for _ in 0..2 {
                frame(Some(egui::Key::Tab));

                frame(None);
            }
            frame(Some(egui::Key::Enter));
            assert!(app.topic == Topic::Voice);
            assert!(app.report.is_none() && app.diagnosis.is_none() && app.release_job.is_none());
        }
    }
}

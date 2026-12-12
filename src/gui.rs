use crate::{
    app_update::{self, Release},
    diagnostics::{self, ConnectionResult, Resource},
    vanguard, voice_log,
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
                .with_inner_size([820.0, 568.0])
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
            Self::Vanguard => Report::Version(vanguard::local_version()),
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
    Version(Option<String>),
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

struct App {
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
        if self.topic != topic && self.diagnosis.is_none() {
            self.topic = topic;
            self.report = None;
            self.link_failed = false;
        }
    }

    fn diagnose(&mut self, ctx: &egui::Context) {
        if self.diagnosis.is_some() {
            return;
        }
        let topic = self.topic;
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
                ui.add_enabled_ui(self.diagnosis.is_none(), |ui| {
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
                    if before != self.ru && matches!(self.report, Some(Report::Voice(Ok(_)))) {
                        self.report = None;
                    }
                });
            });
        });
    }

    fn topics(&mut self, ui: &mut Ui) {
        let wide = ui.available_width() >= 553.0;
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
        let ready = self.diagnosis.is_none();
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 42.), layout, |ui| {
            if !ready {
                ui.disable();
            }
            for topic in Topic::ALL {
                let selected = self.topic == topic;
                let name = match topic {
                    Topic::Connection => self.t("Подключение", "Connection"),
                    Topic::Voice => self.t("Голосовой чат", "Voice chat"),
                    Topic::Vanguard => "Vanguard",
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
                    t("Нужно ли обновление?", "Do you need an update?"),
                    t(
                        "Если в Riot Client доступна кнопка «Играть» и нет ошибки, ничего делать не нужно. Здесь можно посмотреть версию файла на ПК.",
                        "If Riot Client shows Play and no error, there’s nothing to do here. You can check the local file version below.",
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
                    "В игре открой «Настройки» → «Аудио» → «Голосовой чат» и включи «Кольцевую проверку».",
                    "In VALORANT, go to Settings → Audio → Voice Chat and turn on Loopback Test.",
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
            Some(Report::Version(Some(_))) => (
                t("Версия файла Vanguard", "Vanguard file version"),
                t(
                    "Это версия на твоём ПК. Нужна ли установка, определяет Riot Client. Riot Fix не скачивает и не устанавливает Vanguard.",
                    "This is the version on this PC. Riot Client decides if an update is required. Riot Fix never downloads or installs Vanguard.",
                ),
                MUTED,
            ),
            Some(Report::Version(None)) => (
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
            Topic::Vanguard => self.t("Узнать версию", "Check local version"),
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
                Some(Report::Version(Some(version))) => {
                    ui.label(RichText::new(version).monospace().size(20.).color(MINT));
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
            if self.diagnosis.is_none() {
                ui.horizontal_wrapped(|ui| {
                    let button = Button::new(display(self.action(), 15.5).color(BG))
                        .min_size(vec2(181., 43.))
                        .fill(MINT)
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
                        Topic::Vanguard => (
                            self.t("Помощь Riot", "Vanguard help"),
                            Resource::RiotVanguard,
                        ),
                    };
                    self.link(ui, label, resource);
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
                ui.label(self.t(
                    "SHA-256 совпал с данными GitHub. Подпись издателя не проверялась. Закрой Riot Fix и запусти этот файл:",
                    "SHA-256 matched GitHub’s metadata. Publisher signature not checked. Close Riot Fix and run this file:",
                ));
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
                                self.update_panel(ui, compact);
                                if self.link_failed {
                                    ui.label(
                                        RichText::new(self.t(
                                            "Не удалось открыть ссылку в браузере.",
                                            "Couldn’t open the link in your browser.",
                                        ))
                                        .color(WARN),
                                    );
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
    fn changing_topic_discards_old_result_without_starting_an_action() {
        let mut app = App::new(true);
        assert!(app.report.is_none() && app.diagnosis.is_none());
        app.update = Update::Current;
        app.report = Some(Report::Connection(ConnectionResult::Reachable));
        app.select(Topic::Vanguard);
        assert!(app.report.is_none() && app.diagnosis.is_none());
        assert!(matches!(app.update, Update::Current));
        app.report = Some(Report::Version(None));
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

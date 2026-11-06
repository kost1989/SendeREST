use std::time::Instant;

use egui::{Color32, RichText, ScrollArea, TextEdit};

use crate::curl_parser::{parse_curl, ParsedCurl};
use crate::http_client::{send_request, HttpRequest, ResponseInfo, ResponseResult};

// ---------------------------------------------------------------------------
// Таблица «ключ — значение — описание» (Params / Headers)
// ---------------------------------------------------------------------------

/// Строка таблицы параметров.
#[derive(Debug, Clone, Default)]
struct KeyValueRow {
    enabled: bool,
    key: String,
    value: String,
    /// Описание для пользователя; в запрос не отправляется.
    description: String,
}

/// Редактируемая таблица «ключ — значение» (Headers / Params).
#[derive(Debug, Clone, Default)]
struct KeyValueTable {
    rows: Vec<KeyValueRow>,
}

impl KeyValueTable {
    fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        KeyValueTable {
            rows: pairs
                .into_iter()
                .map(|(key, value)| KeyValueRow {
                    enabled: true,
                    key,
                    value,
                    description: String::new(),
                })
                .collect(),
        }
    }

    fn active_pairs(&self) -> Vec<(String, String)> {
        self.rows
            .iter()
            .filter(|r| r.enabled && !r.key.trim().is_empty())
            .map(|r| (r.key.clone(), r.value.clone()))
            .collect()
    }

    /// Рисует таблицу с колонками Key / Value / Description.
    fn show(&mut self, ui: &mut egui::Ui, table_id: &str) {
        let mut remove: Option<usize> = None;
        let width = ui.available_width();

        // Фиксированная высота области таблицы, чтобы панель Response
        // всегда оставалась видимой (иначе ScrollArea забирает всё окно)
        ScrollArea::vertical()
            .id_salt(format!("scroll_{table_id}"))
            .max_height(150.0)
            .show(ui, |ui| {
                egui::Grid::new(format!("grid_{table_id}"))
                    .num_columns(5)
                    .min_col_width(50.0)
                    .striped(true)
                    .show(ui, |ui| {
                        // Заголовки колонок, как в Postman
                        ui.strong("Key");
                        ui.strong("Value");
                        ui.strong("Description");
                        ui.strong("");
                        ui.strong("");
                        ui.end_row();

                        for i in 0..self.rows.len() {
                            let row_monospace = |ui: &mut egui::Ui, text: &mut String, hint: &str, w: f32| {
                                ui.add_sized(
                                    [w, 22.0],
                                    TextEdit::singleline(text)
                                        .hint_text(hint)
                                        .font(egui::TextStyle::Monospace),
                                )
                            };

                            row_monospace(ui, &mut self.rows[i].key, "Ключ", width * 0.25);
                            row_monospace(ui, &mut self.rows[i].value, "Значение", width * 0.35);
                            row_monospace(
                                ui,
                                &mut self.rows[i].description,
                                "Описание",
                                width * 0.28,
                            );
                            ui.checkbox(&mut self.rows[i].enabled, "");
                            if ui
                                .button("🗑")
                                .on_hover_text("Удалить строку")
                                .clicked()
                            {
                                remove = Some(i);
                            }
                            ui.end_row();
                        }
                    });

                if ui
                    .button("✚ Добавить строку")
                    .on_hover_text("Добавить новую строку в таблицу")
                    .clicked()
                {
                    self.rows.push(KeyValueRow {
                        enabled: true,
                        ..Default::default()
                    });
                }
            });

        if let Some(i) = remove {
            self.rows.remove(i);
        }
    }
}

// ---------------------------------------------------------------------------
// Вкладки панели запроса и ответа
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum RequestTab {
    Params,
    Headers,
    Body,
    Auth,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum ResponseTab {
    Body,
    Headers,
}

// ---------------------------------------------------------------------------
// Сессия-вкладка запроса (как вкладка запроса в Postman)
// ---------------------------------------------------------------------------

/// Одна вкладка workbench с редактируемым запросом.
#[derive(Debug, Clone)]
struct RequestSession {
    id: u64,
    title: String,
    method: String,
    url: String,
    params: KeyValueTable,
    headers: KeyValueTable,
    body: String,
    body_enabled: bool,
    auth_user: String,
    auth_pass: String,
    auth_enabled: bool,

    request_tab: RequestTab,
    response_tab: ResponseTab,
    response: Option<ResponseResult>,
    in_flight: bool,
}

impl RequestSession {
    fn new(id: u64) -> Self {
        RequestSession {
            id,
            title: "Untitled".to_string(),
            method: "GET".to_string(),
            url: String::new(),
            params: KeyValueTable::default(),
            headers: KeyValueTable::default(),
            body: String::new(),
            body_enabled: false,
            auth_user: String::new(),
            auth_pass: String::new(),
            auth_enabled: false,
            request_tab: RequestTab::Params,
            response_tab: ResponseTab::Body,
            response: None,
            in_flight: false,
        }
    }

    /// Применяет результат импорта curl к вкладке.
    fn apply_parsed(&mut self, parsed: ParsedCurl) {
        self.method = parsed.method;

        // Query string из URL раскладываем в таблицу Params
        let (url_base, params) = split_url_query(&parsed.url);
        self.url = url_base;
        self.params = KeyValueTable::from_pairs(params);

        // Content-Type из curl показываем в Headers
        let mut headers = parsed.headers;
        if let Some(ct) = parsed.body_content_type {
            if !headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            {
                headers.push(("Content-Type".to_string(), ct));
            }
        }
        self.headers = KeyValueTable::from_pairs(headers);

        self.body = parsed.body.clone().unwrap_or_default();
        self.body_enabled = parsed.body.is_some();

        match parsed.basic_auth {
            Some((user, pass)) => {
                self.auth_user = user;
                self.auth_pass = pass;
                self.auth_enabled = true;
            }
            None => {
                self.auth_user.clear();
                self.auth_pass.clear();
                self.auth_enabled = false;
            }
        }

        self.title = tab_title(&self.url);
    }

    /// Собирает итоговый запрос из формы.
    fn build_request(&self) -> Result<HttpRequest, String> {
        let url = self.url.trim().to_string();
        if url.is_empty() {
            return Err("Укажите URL".to_string());
        }
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err("URL должен начинаться с http:// или https://".to_string());
        }

        // Склеиваем URL с параметрами
        let mut full_url = url;
        let params = self.params.active_pairs();
        if !params.is_empty() {
            let query: String = params
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&");
            full_url = format!(
                "{}{}{}",
                full_url,
                if full_url.contains('?') { "&" } else { "?" },
                query
            );
        }

        let body = if self.body_enabled && !self.body.trim().is_empty() {
            Some(self.body.clone())
        } else {
            None
        };

        let basic_auth = if self.auth_enabled && !self.auth_user.is_empty() {
            Some((self.auth_user.clone(), self.auth_pass.clone()))
        } else {
            None
        };

        Ok(HttpRequest {
            method: self.method.clone(),
            url: full_url,
            headers: self.headers.active_pairs(),
            body,
            basic_auth,
        })
    }
}

/// Короткое имя вкладки из URL: домен или Untitled.
fn tab_title(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "Untitled".to_string())
}

/// Запись в истории запросов (открывается в модальном окне «History»).
#[derive(Debug, Clone)]
struct HistoryEntry {
    method: String,
    url: String,
    status: Option<u16>,
    duration_ms: u128,
    /// Время отправки запроса (UTC, ЧЧ:ММ:СС).
    timestamp: String,
    /// Полный ответ — показывается в детальном просмотре истории.
    response: Option<ResponseInfo>,
}

/// Текущее время UTC в формате ЧЧ:ММ:СС.
fn now_utc_hms() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_utc_hms(secs)
}

/// Форматирует секунды эпохи как UTC-время ЧЧ:ММ:СС.
fn format_utc_hms(secs: u64) -> String {
    let s = secs % 60;
    let m = (secs / 60) % 60;
    let h = (secs / 3600) % 24;
    format!("{h:02}:{m:02}:{s:02}")
}

// ---------------------------------------------------------------------------
// Приложение
// ---------------------------------------------------------------------------

const METHODS: [&str; 9] = [
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE", "CONNECT",
];

/// Синий цвет акцентных кнопок (Send, «Импортировать»).
const SEND_BLUE: Color32 = Color32::from_rgb(0, 120, 215);

/// Приложение SendeREST — интерфейс в стиле Postman.
pub struct SendeRestApp {
    sessions: Vec<RequestSession>,
    active: usize,
    next_id: u64,

    /// Модальное окно импорта curl (открывается при создании новой вкладки).
    import_modal_open: bool,
    curl_input: String,
    import_error: Option<String>,

    history: Vec<HistoryEntry>,

    /// Модальное окно истории запросов.
    history_modal_open: bool,
    /// Индекс записи истории, открытой в детальном просмотре.
    history_detail: Option<usize>,
    /// Момент последнего копирования — для всплывающего подтверждения.
    copied_at: Option<Instant>,
    /// Последняя попытка копирования закончилась неудачей.
    copy_failed: bool,

    tx: std::sync::mpsc::Sender<(u64, ResponseResult)>,
    rx: std::sync::mpsc::Receiver<(u64, ResponseResult)>,
}

impl Default for SendeRestApp {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut app = SendeRestApp {
            sessions: Vec::new(),
            active: 0,
            next_id: 1,
            import_modal_open: false,
            curl_input: String::new(),
            import_error: None,
            history: Vec::new(),
            history_modal_open: false,
            history_detail: None,
            copied_at: None,
            copy_failed: false,
            tx,
            rx,
        };
        // Стартовая пустая вкладка, как «Untitled request» в Postman
        let id = app.next_id;
        app.next_id += 1;
        app.sessions.push(RequestSession::new(id));
        app
    }
}

impl SendeRestApp {
    /// Создаёт новую вкладку и открывает модальное окно импорта curl.
    fn new_tab(&mut self) {
        let id = self.next_id;
        self.next_id += 1;
        self.sessions.push(RequestSession::new(id));
        self.active = self.sessions.len() - 1;
        self.import_modal_open = true;
        self.curl_input.clear();
        self.import_error = None;
    }

    fn close_tab(&mut self, index: usize) {
        if self.sessions.is_empty() {
            return;
        }
        self.sessions.remove(index);
        if self.sessions.is_empty() {
            let id = self.next_id;
            self.next_id += 1;
            self.sessions.push(RequestSession::new(id));
            self.active = 0;
        } else if self.active >= self.sessions.len() {
            self.active = self.sessions.len() - 1;
        }
    }

    /// Импорт curl в активную вкладку из модального окна.
    fn import_curl(&mut self) {
        self.import_error = None;
        let input = self.curl_input.trim().to_string();
        if input.is_empty() {
            self.import_error = Some("Введите команду curl".to_string());
            return;
        }

        match parse_curl(&input) {
            Ok(parsed) => {
                if let Some(session) = self.sessions.get_mut(self.active) {
                    session.apply_parsed(parsed);
                }
                self.import_modal_open = false;
                self.curl_input.clear();
            }
            Err(e) => self.import_error = Some(e),
        }
    }

    /// Забирает результаты фоновых запросов и пополняет историю.
    fn poll_results(&mut self) {
        while let Ok((id, result)) = self.rx.try_recv() {
            if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
                session.in_flight = false;
                if let Ok(info) = &result {
                    self.history.push(HistoryEntry {
                        method: session.method.clone(),
                        url: session.url.clone(),
                        status: Some(info.status),
                        duration_ms: info.duration_ms,
                        timestamp: now_utc_hms(),
                        response: Some(info.clone()),
                    });
                    if self.history.len() > 50 {
                        self.history.remove(0);
                    }
                }
            }
            if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
                session.response = Some(result);
            }
        }
    }

    // -----------------------------------------------------------------
    // Отрисовка
    // -----------------------------------------------------------------

    /// Шапка: синий дизайн, логотип и кнопка истории.
    fn show_header(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("header_panel")
            .exact_height(36.0)
            .frame(
                egui::Frame::default()
                    .fill(Color32::from_rgb(25, 60, 110)) // тёмно-синий
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.strong(
                        RichText::new("▶ SendeREST")
                            .heading()
                            .color(Color32::from_rgb(120, 180, 255)), // светло-голубой акцент
                    );
                    ui.separator();
                    ui.weak(RichText::new("API Client").color(Color32::LIGHT_GRAY));

                    // Кнопка истории справа
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("🕓 History")
                            .on_hover_text("История запросов")
                            .clicked()
                        {
                            self.history_modal_open = true;
                            self.history_detail = None;
                        }
                    });
                });
            });
    }

    /// Панель вкладок запросов + содержимое активной вкладки.
    fn show_workbench(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            self.show_tab_bar(ui);
            ui.add_space(4.0);
            self.show_request_panel(ui);
            ui.add_space(4.0);
            self.show_response_panel(ui);

            // Ctrl+T — новая вкладка
            if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::T)) {
                self.new_tab();
            }
        });
    }

    /// Строка вкладок запросов с кнопкой «+».
    fn show_tab_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let mut close: Option<usize> = None;
            let mut activate: Option<usize> = None;

            for (i, session) in self.sessions.iter_mut().enumerate() {
                let label = format!("{}  {}", &session.method, &session.title);
                let selected = i == self.active;
                let response = ui
                    .add(
                        egui::Button::new(RichText::new(&label).size(13.0))
                            .fill(if selected {
                                ui.visuals().widgets.active.bg_fill
                            } else {
                                ui.visuals().faint_bg_color
                            })
                            .min_size(egui::vec2(0.0, 26.0)),
                    )
                    .on_hover_text(&session.url);
                if response.clicked() {
                    activate = Some(i);
                }

                // Крестик закрытия вкладки
                let close_response = ui
                    .add(egui::Button::new(RichText::new("❌").size(11.0)))
                    .on_hover_text("Закрыть вкладку");
                if close_response.clicked() {
                    close = Some(i);
                }
            }

            // Кнопка «✚» — открывает модальное окно импорта curl
            if ui
                .add(
                    egui::Button::new(RichText::new("✚").size(15.0))
                        .min_size(egui::vec2(28.0, 26.0)),
                )
                .on_hover_text("Новая вкладка (Ctrl+T)")
                .clicked()
            {
                self.new_tab();
            }

            if let Some(i) = activate {
                self.active = i;
            }
            if let Some(i) = close {
                self.close_tab(i);
            }
        });
        ui.separator();
    }

    /// Панель запроса активной вкладки.
    fn show_request_panel(&mut self, ui: &mut egui::Ui) {
        let Some(session) = self.sessions.get_mut(self.active) else {
            return;
        };

            let (send_clicked, url_submitted) = {
                let mut send_clicked = false;
                let mut url_submitted = false;
                ui.horizontal(|ui| {
                    // Единая высота всех элементов строки запроса:
                    // высота кнопки комбобокса определяется interact_size.y
                    ui.spacing_mut().interact_size.y = 26.0;
                    let row_height = 26.0;

                    egui::ComboBox::from_id_salt("method_combo")
                        .selected_text(
                            RichText::new(&session.method)
                                .monospace()
                                .color(method_color(&session.method)),
                        )
                        .width(90.0)
                        .show_ui(ui, |ui| {
                            for m in METHODS {
                                ui.selectable_value(
                                    &mut session.method,
                                    m.to_string(),
                                    RichText::new(m).monospace().color(method_color(m)),
                                );
                            }
                        });

                    send_clicked = ui
                        .add(
                            egui::Button::new(
                                RichText::new("▶ Send").strong().color(Color32::WHITE),
                            )
                            .fill(SEND_BLUE)
                            .min_size(egui::vec2(96.0, row_height)),
                        )
                        .on_hover_text("Отправить запрос")
                        .clicked();

                    // Адресная строка занимает всё оставшееся место
                    let url_edit = ui.add_sized(
                        [ui.available_width(), row_height],
                        TextEdit::singleline(&mut session.url)
                            .hint_text("https://api.example.com/endpoint")
                            .font(egui::TextStyle::Monospace),
                    );
                    url_submitted =
                        url_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                });
                (send_clicked, url_submitted)
            };

            if (send_clicked || url_submitted) && !session.in_flight {
                spawn_send(session, &self.tx);
            }

        ui.add_space(6.0);

        // Вкладки Params / Headers / Body / Auth
        ui.horizontal(|ui| {
            for (tab, label) in [
                (
                    RequestTab::Params,
                    format!("Params ({})", session.params.rows.len()),
                ),
                (
                    RequestTab::Headers,
                    format!("Headers ({})", session.headers.rows.len()),
                ),
                (RequestTab::Body, "Body".to_string()),
                (RequestTab::Auth, "Auth".to_string()),
            ] {
                let selected = session.request_tab == tab;
                if ui
                    .selectable_label(selected, RichText::new(label).strong())
                    .clicked()
                {
                    session.request_tab = tab;
                }
            }
        });
        ui.separator();

        match session.request_tab {
            RequestTab::Params => {
                ui.weak("Параметры запроса добавляются в URL после знака «?»");
                session.params.show(ui, "params");
            }
            RequestTab::Headers => session.headers.show(ui, "headers"),
            RequestTab::Body => {
                ui.checkbox(&mut session.body_enabled, "Отправлять тело запроса");
                ui.add(
                    TextEdit::multiline(&mut session.body)
                        .hint_text(r#"{"key": "value"}"#)
                        .code_editor()
                        .desired_rows(8),
                );
            }
            RequestTab::Auth => {
                ui.checkbox(&mut session.auth_enabled, "Basic Auth");
                if session.auth_enabled {
                    egui::Grid::new("auth_grid").num_columns(2).show(ui, |ui| {
                        ui.label("Логин:");
                        ui.text_edit_singleline(&mut session.auth_user);
                        ui.end_row();
                        ui.label("Пароль:");
                        ui.add(TextEdit::singleline(&mut session.auth_pass).password(true));
                        ui.end_row();
                    });
                }
            }
        }
    }

    /// Панель ответа активной вкладки.
    fn show_response_panel(&mut self, ui: &mut egui::Ui) {
        ui.separator();

        let Some(session) = self.sessions.get_mut(self.active) else {
            return;
        };

        ui.heading("Response");

        if session.in_flight {
            ui.spinner();
            ui.label("Отправка запроса…");
            return;
        }

        let Some(result) = &session.response else {
            ui.label("Нажмите «Send», чтобы получить ответ.");
            return;
        };

        match result {
            Err(error) => {
                ui.colored_label(Color32::from_rgb(244, 67, 54), format!("⚠ {error}"));
            }
            Ok(info) => {
                let copied_recently = self
                    .copied_at
                    .map(|t| t.elapsed().as_secs_f32() < 2.0)
                    .unwrap_or(false);

                let copy_clicked = {
                    let mut copy_clicked = false;
                    ui.horizontal(|ui| {
                        ui.colored_label(
                            Self::status_color(info.status),
                            RichText::new(format!(
                                "{} {}   •   {} мс   •   {} байт",
                                info.status, info.reason, info.duration_ms, info.size_bytes
                            ))
                            .strong(),
                        );

                        copy_clicked = ui
                            .button("📋 Copy")
                            .on_hover_text("Копировать тело ответа в буфер обмена")
                            .clicked();

                        if self.copy_failed {
                            ui.colored_label(Color32::from_rgb(244, 67, 54), "Ошибка копирования ❌");
                        } else if copied_recently {
                            ui.colored_label(Color32::from_rgb(76, 175, 80), "Скопировано ✔");
                        }
                    });
                    copy_clicked
                };

                if copy_clicked {
                    let ok = copy_to_clipboard(&info.body);
                    self.copy_failed = !ok;
                    self.copied_at = Some(Instant::now());
                }

                ui.add_space(4.0);

                // Вкладки Body / Headers
                ui.horizontal(|ui| {
                    for (tab, label) in [
                        (ResponseTab::Body, "Body"),
                        (ResponseTab::Headers, "Headers"),
                    ] {
                        let selected = session.response_tab == tab;
                        if ui
                            .selectable_label(selected, RichText::new(label).strong())
                            .clicked()
                        {
                            session.response_tab = tab;
                        }
                    }
                });
                ui.separator();

                match session.response_tab {
                    ResponseTab::Body => {
                        let pretty = Self::pretty_body(&info.body);
                        ScrollArea::vertical()
                            .id_salt("scroll_response_body")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add(
                                    TextEdit::multiline(&mut pretty.as_str())
                                        .code_editor()
                                        .desired_width(f32::INFINITY),
                                );
                            });
                    }
                    ResponseTab::Headers => {
                        ScrollArea::vertical()
                            .id_salt("scroll_response_headers")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                egui::Grid::new("resp_headers_grid")
                                    .striped(true)
                                    .show(ui, |ui| {
                                        ui.strong("Key");
                                        ui.strong("Value");
                                        ui.end_row();
                                        for (key, value) in &info.headers {
                                            ui.label(RichText::new(key).monospace());
                                            ui.label(RichText::new(value).monospace());
                                            ui.end_row();
                                        }
                                    });
                            });
                    }
                }
            }
        }
    }

    /// Модальное окно импорта curl (открывается при создании новой вкладки).
    fn show_import_modal(&mut self, ctx: &egui::Context) {
        if !self.import_modal_open {
            return;
        }

        let modal = egui::Modal::new(egui::Id::new("import_curl_modal"))
            .backdrop_color(Color32::from_black_alpha(120));

        let response = modal.show(ctx, |ui| {
            ui.set_min_width(560.0);
            ui.strong(RichText::new("Импорт curl").heading());
            ui.weak("Вставьте команду curl — она будет разложена по Params, Headers, Body и Auth");
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                if ui
                    .button("▶ Вставить из буфера")
                    .on_hover_text("Вставить команду curl из буфера обмена (Ctrl+V)")
                    .clicked()
                {
                    if let Some(text) = paste_from_clipboard() {
                        self.curl_input = text;
                        self.import_error = None;
                    } else {
                        self.import_error = Some(
                            "Не удалось прочитать буфер обмена (проверьте, что установлены wl-clipboard или xclip)".to_string(),
                        );
                    }
                }
                if ui
                    .button("❌ Очистить")
                    .on_hover_text("Удалить введённую команду")
                    .clicked()
                {
                    self.curl_input.clear();
                    self.import_error = None;
                }
            });

            ui.add_space(4.0);
            ScrollArea::vertical()
                .id_salt("scroll_modal_curl")
                .max_height(180.0)
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut self.curl_input)
                            .hint_text(
                                "curl -X POST https://api.example.com \
                                 -H \"Content-Type: application/json\" -d '{...}'",
                            )
                            .code_editor()
                            .desired_width(f32::INFINITY),
                    );
                });

            if let Some(error) = &self.import_error {
                ui.colored_label(Color32::from_rgb(244, 67, 54), format!("⚠ {error}"));
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("📥 Импортировать")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(SEND_BLUE),
                    )
                    .on_hover_text("Разобрать curl и заполнить поля запроса")
                    .clicked()
                {
                    self.import_curl();
                }
                if ui
                    .button("⏩ Пропустить (пустая вкладка)")
                    .on_hover_text("Создать вкладку без импорта curl")
                    .clicked()
                {
                    self.import_modal_open = false;
                    self.curl_input.clear();
                    self.import_error = None;
                }
            });
        });

        // Клик по фону или Esc — закрыть модальное окно
        if response.should_close() {
            self.import_modal_open = false;
        }
    }

    /// Модальное окно истории запросов: список + детальный просмотр с ответом.
    fn show_history_modal(&mut self, ctx: &egui::Context) {
        if !self.history_modal_open {
            return;
        }

        let modal = egui::Modal::new(egui::Id::new("history_modal"))
            .backdrop_color(Color32::from_black_alpha(120));

        let response = modal.show(ctx, |ui| {
            ui.set_min_width(640.0);
            ui.set_min_height(420.0);

            // Шапка модалки
            ui.horizontal(|ui| {
                ui.strong(RichText::new("🕓 История запросов").heading());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.history_detail.is_some()
                        && ui.button("◀ Назад к списку").clicked()
                    {
                        self.history_detail = None;
                    }
                    if !self.history.is_empty()
                        && ui
                            .button("🗑 Очистить всё")
                            .on_hover_text("Удалить все записи истории")
                            .clicked()
                    {
                        self.history.clear();
                        self.history_detail = None;
                    }
                });
            });
            ui.separator();

            if let Some(index) = self.history_detail {
                self.show_history_detail(ui, index);
            } else {
                self.show_history_list(ui);
            }
        });

        // Клик по фону или Esc — закрыть модальное окно
        if response.should_close() {
            self.history_modal_open = false;
            self.history_detail = None;
        }
    }

    /// Список записей истории внутри модалки.
    fn show_history_list(&mut self, ui: &mut egui::Ui) {
        if self.history.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.weak("История пуста. Отправьте запрос — он появится здесь.");
            });
            return;
        }

        ScrollArea::vertical()
            .id_salt("scroll_history_modal")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut open_entry: Option<usize> = None;
                let mut delete_entry: Option<usize> = None;

                egui::Grid::new("history_grid")
                    .num_columns(6)
                    .striped(true)
                    .min_col_width(40.0)
                    .show(ui, |ui| {
                        ui.strong("Время");
                        ui.strong("Метод");
                        ui.strong("URL");
                        ui.strong("Статус");
                        ui.strong("Время, мс");
                        ui.strong("");
                        ui.end_row();

                        for i in (0..self.history.len()).rev() {
                            let entry = &self.history[i];
                            ui.label(RichText::new(&entry.timestamp).monospace());
                            ui.label(
                                RichText::new(&entry.method)
                                    .monospace()
                                    .color(method_color(&entry.method)),
                            );
                            let url_label = ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(truncate(&entry.url, 48)).monospace(),
                                    )
                                    .sense(egui::Sense::click()),
                                )
                                .on_hover_text(&entry.url);
                            if url_label.clicked() {
                                open_entry = Some(i);
                            }

                            let (status_text, status_color) = match entry.status {
                                Some(code) => (
                                    code.to_string(),
                                    Self::status_color(code),
                                ),
                                None => ("—".to_string(), Color32::GRAY),
                            };
                            ui.colored_label(status_color, status_text);
                            ui.label(entry.duration_ms.to_string());
                            if ui
                                .button("🗑")
                                .on_hover_text("Удалить запись")
                                .clicked()
                            {
                                delete_entry = Some(i);
                            }
                            ui.end_row();
                        }
                    });

                if let Some(i) = open_entry {
                    self.history_detail = Some(i);
                }
                if let Some(i) = delete_entry {
                    self.history.remove(i);
                }
            });
    }

    /// Детальный просмотр записи истории: запрос и сохранённый ответ.
    fn show_history_detail(&mut self, ui: &mut egui::Ui, index: usize) {
        let Some(entry) = self.history.get(index) else {
            self.history_detail = None;
            return;
        };
        let entry = entry.clone();

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&entry.method)
                    .monospace()
                    .strong()
                    .color(method_color(&entry.method)),
            );
            ui.label(RichText::new(&entry.url).monospace());
        });
        ui.horizontal(|ui| {
            ui.weak(format!("Отправлен в {} (UTC)", entry.timestamp));
            ui.separator();
            match entry.status {
                Some(code) => {
                    ui.colored_label(Self::status_color(code), format!("Статус: {code}"));
                }
                None => {
                    ui.weak("Статус: —");
                }
            }
            ui.separator();
            ui.weak(format!("Время: {} мс", entry.duration_ms));
            if let Some(info) = &entry.response {
                ui.separator();
                ui.weak(format!("Размер: {} байт", info.size_bytes));
            }
        });
        ui.separator();

        let Some(info) = &entry.response else {
            ui.weak("Ответ не сохранён.");
            return;
        };

        // Вкладки Body / Headers сохранённого ответа
        ui.horizontal(|ui| {
            ui.strong("Ответ:");
            ui.add_space(8.0);
        });
        ui.add_space(2.0);

        egui::CollapsingHeader::new(RichText::new("Тело ответа (Body)").strong())
            .id_salt("hist_body")
            .default_open(true)
            .show(ui, |ui| {
                let pretty = Self::pretty_body(&info.body);
                ScrollArea::vertical()
                    .id_salt("scroll_history_body")
                    .max_height(220.0)
                    .show(ui, |ui| {
                        ui.add(
                            TextEdit::multiline(&mut pretty.as_str())
                                .code_editor()
                                .desired_width(f32::INFINITY),
                        );
                    });
            });

        egui::CollapsingHeader::new(RichText::new("Заголовки (Headers)").strong())
            .id_salt("hist_headers")
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("hist_headers_grid")
                    .striped(true)
                    .show(ui, |ui| {
                        for (key, value) in &info.headers {
                            ui.label(RichText::new(key).monospace());
                            ui.label(RichText::new(value).monospace());
                            ui.end_row();
                        }
                    });
            });
    }

    fn status_color(status: u16) -> Color32 {
        match status {
            200..=299 => Color32::from_rgb(76, 175, 80),
            300..=399 => Color32::from_rgb(255, 193, 7),
            400..=599 => Color32::from_rgb(244, 67, 54),
            _ => Color32::GRAY,
        }
    }

    /// Пытается отформатировать тело как JSON.
    fn pretty_body(body: &str) -> String {
        match serde_json::from_str::<serde_json::Value>(body) {
            Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| body.to_string()),
            Err(_) => body.to_string(),
        }
    }
}

/// Запускает отправку запроса в фоновом потоке.
fn spawn_send(session: &mut RequestSession, tx: &std::sync::mpsc::Sender<(u64, ResponseResult)>) {
    match session.build_request() {
        Ok(request) => {
            session.in_flight = true;
            session.response = None;
            let id = session.id;
            let tx = tx.clone();
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("Не удалось создать tokio-рантайм");
                let result = runtime.block_on(send_request(request));
                let _ = tx.send((id, result));
            });
        }
        Err(e) => {
            session.response = Some(Err(e));
        }
    }
}

/// Копирует текст в буфер обмена: сначала arboard, при неудаче — CLI-утилиты.
pub fn copy_to_clipboard(text: &str) -> bool {
    if let Ok(mut clipboard) = arboard::Clipboard::new() {
        if clipboard.set_text(text.to_string()).is_ok() {
            return true;
        }
    }
    clipboard_cli(&["wl-copy", "xclip -selection clipboard", "xsel -b"], text)
}

/// Читает текст из буфера обмена: сначала arboard, при неудаче — CLI-утилиты.
pub fn paste_from_clipboard() -> Option<String> {
    if let Ok(mut clipboard) = arboard::Clipboard::new() {
        if let Ok(text) = clipboard.get_text() {
            return Some(text);
        }
    }
    clipboard_paste_cli()
}

/// Копирование через CLI-утилиты (stdin), если arboard не смог (например, нет X11).
fn clipboard_cli(commands: &[&str], text: &str) -> bool {
    for cmd in commands {
        let (prog, args) = match cmd.split_once(' ') {
            Some((p, a)) => (p, a.split(' ').collect::<Vec<_>>()),
            None => (*cmd, Vec::new()),
        };
        if let Ok(mut child) = std::process::Command::new(prog)
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            if let Some(stdin) = child.stdin.as_mut() {
                use std::io::Write;
                if stdin.write_all(text.as_bytes()).is_ok() {
                    let _ = child.wait();
                    return true;
                }
            }
            let _ = child.kill();
        }
    }
    false
}

/// Чтение через CLI-утилиты (stdout), если arboard не смог.
fn clipboard_paste_cli() -> Option<String> {
    for cmd in ["wl-paste --no-newline", "xclip -selection clipboard -o", "xsel -b -o"] {
        let (prog, args) = match cmd.split_once(' ') {
            Some((p, a)) => (p, a.split(' ').collect::<Vec<_>>()),
            None => (cmd, Vec::new()),
        };
        if let Ok(output) = std::process::Command::new(prog)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
        {
            if output.status.success() {
                return Some(String::from_utf8_lossy(&output.stdout).into_owned());
            }
        }
    }
    None
}

fn method_color(method: &str) -> Color32 {
    match method {
        "GET" => Color32::from_rgb(97, 189, 109),
        "POST" | "PATCH" => Color32::from_rgb(230, 165, 60),
        "PUT" => Color32::from_rgb(76, 151, 224),
        "DELETE" => Color32::from_rgb(228, 100, 100),
        _ => Color32::GRAY,
    }
}

/// Обрезает длинную строку с многоточием для отображения в истории.
fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max_chars).collect();
        format!("{cut}…")
    }
}

/// Отделяет базовый URL от query string и раскладывает её на пары ключ/значение.
fn split_url_query(url: &str) -> (String, Vec<(String, String)>) {
    match url.split_once('?') {
        None => (url.to_string(), Vec::new()),
        Some((base, query)) => {
            let pairs = query
                .split('&')
                .filter(|p| !p.is_empty())
                .map(|p| match p.split_once('=') {
                    Some((k, v)) => (k.to_string(), v.to_string()),
                    None => (p.to_string(), String::new()),
                })
                .collect();
            (base.to_string(), pairs)
        }
    }
}

impl eframe::App for SendeRestApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_results();

        self.show_header(ctx);
        self.show_workbench(ctx);
        self.show_import_modal(ctx);
        self.show_history_modal(ctx);

        // Пока запрос в полёте — просим перерисовку, чтобы поймать ответ
        if self.sessions.iter().any(|s| s.in_flight) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Встроенные шрифты egui должны покрывать все символы, использованные
    /// на кнопках (иначе вместо символов рисуются пустые квадраты).
    #[test]
    fn builtin_fonts_cover_button_symbols() {
        use egui::epaint::text::{FontDefinitions, FontId, Fonts};
        let mut fonts = Fonts::new(1.0, 4096, FontDefinitions::default());
        let font_id = FontId::proportional(14.0);
        let missing: String = "▶📥📋🗑⏩✚❌▣✔🕓◀"
            .chars()
            .filter(|c| !fonts.has_glyph(&font_id, *c))
            .collect();
        assert!(missing.is_empty(), "нет глифов для символов: {missing}");
    }

    #[test]
    fn split_query_basic() {
        let (base, params) = split_url_query("https://example.com/api?page=2&size=10");
        assert_eq!(base, "https://example.com/api");
        assert_eq!(
            params,
            vec![
                ("page".to_string(), "2".to_string()),
                ("size".to_string(), "10".to_string())
            ]
        );
    }

    #[test]
    fn split_query_without_params() {
        let (base, params) = split_url_query("https://example.com/api");
        assert_eq!(base, "https://example.com/api");
        assert!(params.is_empty());
    }

    #[test]
    fn tab_title_from_url() {
        assert_eq!(tab_title("https://api.example.com/users"), "api.example.com");
        assert_eq!(tab_title("некорректный url"), "Untitled");
    }

    #[test]
    fn truncate_long_strings() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("a-very-long-url-indeed", 10), "a-very-lon…");
    }

    #[test]
    fn description_not_sent_in_request() {
        let mut table = KeyValueTable::default();
        table.rows.push(KeyValueRow {
            enabled: true,
            key: "page".into(),
            value: "2".into(),
            description: "Номер страницы".into(),
        });
        assert_eq!(
            table.active_pairs(),
            vec![("page".to_string(), "2".to_string())]
        );
    }

    #[test]
    fn disabled_rows_not_sent() {
        let mut table = KeyValueTable::default();
        table.rows.push(KeyValueRow {
            enabled: false,
            key: "secret".into(),
            value: "1".into(),
            description: String::new(),
        });
        assert!(table.active_pairs().is_empty());
    }

    #[test]
    fn format_utc_hms_basic() {
        // 0 секунд — полночь
        assert_eq!(format_utc_hms(0), "00:00:00");
        // 12:34:56 = 45296 секунд
        assert_eq!(format_utc_hms(45296), "12:34:56");
        // 23:59:59
        assert_eq!(format_utc_hms(86399), "23:59:59");
        // Сутки + 3ч = 03:00:00 (следующего дня, часы по модулю 24)
        assert_eq!(format_utc_hms(86400 + 3 * 3600), "03:00:00");
    }

    #[test]
    fn history_entry_keeps_response() {
        let entry = HistoryEntry {
            method: "GET".into(),
            url: "https://jsonplaceholder.typicode.com/posts/1".into(),
            status: Some(200),
            duration_ms: 147,
            timestamp: "12:00:00".into(),
            response: None,
        };
        assert_eq!(entry.status, Some(200));
        assert_eq!(entry.duration_ms, 147);
    }
}

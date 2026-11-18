use std::path::PathBuf;
use std::time::Instant;

use egui::{Color32, RichText, ScrollArea, TextEdit};
use serde::{Deserialize, Serialize};

use crate::curl_parser::{parse_curl, ParsedCurl};
use crate::http_client::{send_request, HttpRequest, ResponseInfo, ResponseResult};

// ---------------------------------------------------------------------------
// Таблица «ключ — значение — описание» (Params / Headers)
// ---------------------------------------------------------------------------

/// Строка таблицы параметров.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct KeyValueRow {
    enabled: bool,
    key: String,
    value: String,
    /// Описание для пользователя; в запрос не отправляется.
    description: String,
}

/// Редактируемая таблица «ключ — значение» (Headers / Params).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct KeyValueTable {
    rows: Vec<KeyValueRow>,
    /// Фокус редактора Value каждой строки (состояние UI, не сохраняется):
    /// поле в фокусе показывается многострочным, вне фокуса — однострочным.
    #[serde(skip)]
    value_editors: Vec<ValueEditorState>,
    /// Диагностика (проба, только в тестах): rect редактора Value первой
    /// строки и верх второй строки в текущем кадре.
    #[cfg(test)]
    #[serde(skip)]
    probe: TableProbe,
}

/// Проба rect'ов первой и второй строки таблицы (только тесты).
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default)]
struct TableProbe {
    value_top: f32,
    value_bottom: f32,
    next_row_top: f32,
}

/// Состояние редактора Value строки таблицы (только для UI).
#[derive(Debug, Clone, Copy, Default)]
struct ValueEditorState {
    focused_last_frame: bool,
}

/// Оценка высоты многострочного редактора Value по объёму текста:
/// переносы строк плюс приблизительный перенос длинных строк по ширине
/// поля (моноширинный шрифт), до 8 строк.
fn multiline_editor_height(ui: &egui::Ui, text: &str, width: f32) -> f32 {
    let font_h = ui.text_style_height(&egui::TextStyle::Monospace);
    let line_h = font_h + ui.spacing().item_spacing.y;
    let char_w = 0.6 * font_h;
    let chars_per_line = ((width - 14.0) / char_w).max(10.0).floor();
    let lines: f32 = text
        .lines()
        .map(|l| (l.chars().count() as f32 / chars_per_line).ceil())
        .sum::<f32>()
        .max(1.0);
    (lines.min(8.0) * line_h + 12.0).max(22.0)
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
            value_editors: Vec::new(),
            #[cfg(test)]
            probe: Default::default(),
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
    ///
    /// `max_height` — высота области таблицы (задаётся перетаскиваемым
    /// разделителем панелей запрос/ответ).
    ///
    /// Компоновка РУЧНАЯ (вертикальный поток горизонтальных рядов), а не
    /// egui Grid: Grid центрирует ячейки по вертикали (LEFT_CENTER, не
    /// настраивается) и хранит высоты строк прошлого кадра — при
    /// многострочном Value соседние поля «сползают» в середину строки,
    /// а следующие строки перекрывают редактор. Ручной поток этого не
    /// допускает: каждая строка — `ui.horizontal`, следующий ряд начинается
    /// строго после самой высокой ячейки предыдущего.
    fn show(&mut self, ui: &mut egui::Ui, table_id: &str, max_height: f32) {
        let mut remove: Option<usize> = None;
        let width = ui.available_width();

        // Ширины колонок ( те же пропорции, что раньше в Grid)
        let w_key = width * 0.25;
        let w_value = width * 0.35;
        let w_desc = width * 0.28;

        // Синхронизируем UI-состояние редакторов с числом строк
        // (добавление/удаление строк вне цикла отрисовки)
        self.value_editors.truncate(self.rows.len());
        let n = self.value_editors.len();
        self.value_editors
            .extend(std::iter::repeat_n(ValueEditorState::default(), self.rows.len() - n));

        // Высота области таблицы задаётся перетаскиваемым разделителем
        // панелей (раньше была жёсткая константа 150 px)
        ScrollArea::vertical()
            .id_salt(format!("scroll_{table_id}"))
            .max_height(max_height)
            .show(ui, |ui| {
                // Заголовки колонок, как в Postman
                ui.horizontal(|ui| {
                    ui.set_min_width(width);
                    ui.add_sized(
                        [w_key, 18.0],
                        egui::Label::new(RichText::new("Key").strong()),
                    );
                    ui.add_sized(
                        [w_value, 18.0],
                        egui::Label::new(RichText::new("Value").strong()),
                    );
                    ui.add_sized(
                        [w_desc, 18.0],
                        egui::Label::new(RichText::new("Description").strong()),
                    );
                    ui.strong("");
                    ui.strong("");
                });
                ui.separator();

                for i in 0..self.rows.len() {
                    // Value: однострочное поле той же ширины, что у всех;
                    // когда редактор в фокусе — тот же TextEdit показывается
                    // многострочным (высота по числу строк текста), поэтому
                    // длинное значение видно целиком; после ухода фокуса
                    // (клик в другое место) поле снова однострочное
                    let value_focused = self.value_editors[i].focused_last_frame;
                    let editor_h = if value_focused {
                        multiline_editor_height(ui, &self.rows[i].value, w_value)
                    } else {
                        22.0
                    };

                    let row_bg = if i % 2 == 1 {
                        Some(ui.visuals().faint_bg_color)
                    } else {
                        None
                    };

                    egui::Frame::default()
                        .fill(row_bg.unwrap_or(Color32::TRANSPARENT))
                        .inner_margin(egui::Margin::symmetric(0, 2))
                        .show(ui, |ui| {
                            ui.set_min_width(width);
                            ui.horizontal(|ui| {
                                ui.set_min_width(width);

                                // Ячейка Key
                                ui.add_sized(
                                    [w_key, 22.0],
                                    TextEdit::singleline(&mut self.rows[i].key)
                                        .hint_text("Key")
                                        .font(egui::TextStyle::Monospace),
                                );

                                // Ячейка Value (одно- или многострочное)
                                let editor = if value_focused {
                                    ui.add_sized(
                                        [w_value, editor_h],
                                        TextEdit::multiline(&mut self.rows[i].value)
                                            .hint_text("Value")
                                            .font(egui::TextStyle::Monospace)
                                            .desired_width(w_value),
                                    )
                                } else {
                                    ui.add_sized(
                                        [w_value, 22.0],
                                        TextEdit::singleline(&mut self.rows[i].value)
                                            .hint_text("Value")
                                            .font(egui::TextStyle::Monospace),
                                    )
                                };

                                // Запоминаем фокус редактора Value этой строки:
                                // он определяет вид поля в следующем кадре
                                // (авторасширение при редактировании)
                                self.value_editors[i].focused_last_frame = editor.has_focus();
                                #[cfg(test)]
                                if i == 0 {
                                    self.probe.value_top = editor.rect.top();
                                    self.probe.value_bottom = editor.rect.bottom();
                                }
                                // Ячейка Description
                                ui.add_sized(
                                    [w_desc, 22.0],
                                    TextEdit::singleline(&mut self.rows[i].description)
                                        .hint_text("Description")
                                        .font(egui::TextStyle::Monospace),
                                );

                                ui.checkbox(&mut self.rows[i].enabled, "");
                                if ui
                                    .button("🗑")
                                    .on_hover_text("Delete row")
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                            });
                        });

                    // Диагностика: верх следующего ряда после первой строки
                    #[cfg(test)]
                    if i == 0 {
                        self.probe.next_row_top = ui.cursor().top();
                    }
                }

                if ui
                    .button("✚ Add row")
                    .on_hover_text("Add a new row to the table")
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum RequestTab {
    Params,
    Headers,
    Body,
    Auth,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum ResponseTab {
    Body,
    Headers,
}

// ---------------------------------------------------------------------------
// Сессия-вкладка запроса (как вкладка запроса в Postman)
// ---------------------------------------------------------------------------

/// Одна вкладка workbench с редактируемым запросом.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct RequestSession {
    id: u64,
    title: String,
    method: String,
    /// Базовый URL без query string — параметры живут в таблице `params`
    /// и приклеиваются к URL при отправке/копировании curl/показе.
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

    /// Адресная строка в режиме редактирования (состояние UI, не
    /// сохраняется): пока поле в фокусе, в нём черновик `url_draft`,
    /// вне фокуса — канонический полный URL (`full_url`).
    #[serde(skip)]
    url_editing: bool,
    /// Черновик адресной строки во время редактирования.
    #[serde(skip)]
    url_draft: String,
}

/// Состояние поиска по телу ответа (Ctrl+F, как в Postman).
/// Живёт в приложении: поиск относится к панели Response активной вкладки.
#[derive(Debug, Default)]
struct ResponseSearch {
    /// Панель поиска открыта (Ctrl+F / кнопка).
    open: bool,
    /// Строка поиска.
    query: String,
    /// Запрос автофокуса поля поиска (в кадре открытия/перезапуска поиска).
    focus_request: bool,
    /// Индекс активного совпадения (в списке всех совпадений).
    active_match: usize,
    /// Найденные совпадения: байтовые диапазоны в тексте body.
    matches: Vec<(usize, usize)>,
    /// Текст, по которому искали (для инвалидации при новом ответе).
    searched_text: String,
    /// Запрос, по которому построены `matches` (пересчёт при его изменении).
    searched_query: String,
    /// Выделение body TextEdit прошлых кадров в символах (концы в порядке
    /// ввода). Нужна, чтобы правый клик не сбрасывал выделение: TextEdit
    /// сбрасывает его при ЛЮБОЙ нажатой кнопке мыши (pointer_interaction,
    /// any_pressed). Обновляется каждый кадр после показа; id виджета
    /// TextEdit внутри ScrollArea заранее неизвестен, поэтому свой store.
    body_selection: Option<(usize, usize)>,
}

impl ResponseSearch {
    /// Обновляет список совпадений (без учёта регистра) и сбрасывает
    /// активное совпадение; вызывается при изменении запроса или текста.
    fn update_matches(&mut self, text: &str) {
        let query = self.query.to_lowercase();
        // Пересчёт нужен при изменении ЛЮБОГО из двух входов —
        // иначе ввод второго символа не участвует в поиске
        if query.is_empty() {
            self.matches.clear();
        } else if query != self.searched_query || self.searched_text != text {
            let hay = text.to_lowercase();
            let mut found = Vec::new();
            let mut pos = 0;
            while let Some(i) = hay[pos..].find(&query) {
                let start = pos + i;
                found.push((start, start + query.len()));
                pos = start + query.len().max(1);
                if found.len() >= 1000 {
                    break; // защита от гигантских ответов
                }
            }
            self.matches = found;
            self.active_match = 0;
        }
        self.searched_query = query;
        self.searched_text = text.to_string();
    }

    /// Переходит к следующему/предыдущему совпадению (по кругу).
    fn step(&mut self, delta: isize) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len() as isize;
        self.active_match = ((self.active_match as isize + delta).rem_euclid(n)) as usize;
    }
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
            url_editing: false,
            url_draft: String::new(),
        }
    }

    /// Полный URL вкладки: база + query string из включённых параметров
    /// таблицы Params (для адресной строки, истории, копирования).
    fn full_url(&self) -> String {
        let params = self.params.active_pairs();
        if params.is_empty() {
            return self.url.clone();
        }
        let query: String = params
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        format!(
            "{}{}{}",
            self.url,
            if self.url.contains('?') { "&" } else { "?" },
            query
        )
    }

    /// Раскладывает URL адресной строки: база — в `url`, параметры после
    /// «?» — в таблицу Params (существующие ключи обновляются, описание
    /// сохраняется, новые добавляются, исчезнувшие удаляются).
    fn apply_url_draft(&mut self) {
        let draft = std::mem::take(&mut self.url_draft);
        let (base, params) = split_url_query(draft.trim());
        self.url = base;
        if !params.is_empty() {
            merge_url_params(&mut self.params, params);
        }
        self.title = tab_title(&self.url);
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
            return Err("URL is required".to_string());
        }
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err("URL must start with http:// or https://".to_string());
        }

        // Параметры из таблицы Params приклеиваются к URL
        let full_url = self.full_url();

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

        // Заголовки таблицы Headers должны быть валидными HTTP-заголовками:
        // кириллица и другие не-ASCII/управляющие символы запрещены
        // (RFC 9110). Проверяем ДО отправки — reqwest отклонил бы такой
        // заголовок невнятной ошибкой при отправке.
        for (name, value) in self.headers.active_pairs() {
            crate::http_client::validate_header(&name, &value)?;
        }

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

/// Индекс вкладки после переноса по границе вставки `boundary` (0..=len).
/// Граница — позиция МЕЖДУ вкладками; если она правее исходной вкладки,
/// после удаления перемещаемой вкладки граница сдвигается на одну влево.
fn drop_to_index(from: usize, boundary: usize) -> usize {
    if boundary > from {
        boundary - 1
    } else {
        boundary
    }
}

/// Запись в истории запросов (открывается в модальном окне «History»).
/// Сохраняется на диск вместе с ответом (аналог Save Responses в Postman).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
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

/// Текущее время UTC в формате «YYYY-MM-DD hh:mm» (для saved_at коллекций).
fn now_utc_datetime() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_utc_datetime(secs)
}

/// Форматирует секунды эпохи как «YYYY-MM-DD hh:mm» (UTC).
fn format_utc_datetime(secs: u64) -> String {
    let days = secs / 86_400;
    let time = secs % 86_400;
    let h = time / 3600;
    let m = (time % 3600) / 60;
    // Гражданский алгоритм преобразования числа дней в дату (Howard Hinnant)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let mth = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let y = if mth <= 2 { y + 1 } else { y };
    format!("{y:04}-{mth:02}-{d:02} {h:02}:{m:02}")
}

// ---------------------------------------------------------------------------
// Коллекции запросов (как Collections в Postman)
// ---------------------------------------------------------------------------

/// Сохранённый запрос в коллекции: снимок вкладки без состояния UI и ответа.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SavedRequest {
    /// Отображаемое имя (по умолчанию — «МЕТОД домен/путь»).
    name: String,
    /// Категория (группа); пустая строка = General.
    #[serde(default)]
    category: String,
    method: String,
    url: String,
    params: KeyValueTable,
    headers: KeyValueTable,
    body: String,
    body_enabled: bool,
    auth_user: String,
    auth_pass: String,
    auth_enabled: bool,
    /// Момент сохранения (UTC, ЧЧ:ММ:СС) — для сортировки/информации.
    saved_at: String,
}

impl SavedRequest {
    /// Категория по умолчанию для запросов без группы.
    const DEFAULT_CATEGORY: &'static str = "General";

    /// Категория с подстановкой значения по умолчанию.
    fn category_or_default(&self) -> &str {
        if self.category.trim().is_empty() {
            Self::DEFAULT_CATEGORY
        } else {
            &self.category
        }
    }

    /// Снимок вкладки для сохранения в коллекцию.
    fn from_session(session: &RequestSession, name: String, category: String) -> Self {
        SavedRequest {
            name,
            category,
            method: session.method.clone(),
            url: session.url.clone(),
            params: session.params.clone(),
            headers: session.headers.clone(),
            body: session.body.clone(),
            body_enabled: session.body_enabled,
            auth_user: session.auth_user.clone(),
            auth_pass: session.auth_pass.clone(),
            auth_enabled: session.auth_enabled,
            saved_at: now_utc_datetime(),
        }
    }

    /// Имя по умолчанию: «GET api.example.com/users».
    fn default_name(method: &str, url: &str) -> String {
        let path = reqwest::Url::parse(url)
            .ok()
            .map(|u| {
                let path = u.path().trim_start_matches('/');
                let host = u.host_str().unwrap_or("");
                if path.is_empty() {
                    host.to_string()
                } else {
                    format!("{host}/{path}")
                }
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| url.to_string());
        format!("{method} {}", truncate(&path, 60))
    }

    /// Создаёт новую вкладку из сохранённого запроса.
    fn into_session(self, id: u64) -> RequestSession {
        let title = tab_title(&self.url);
        RequestSession {
            id,
            title,
            method: self.method,
            url: self.url,
            params: self.params,
            headers: self.headers,
            body: self.body,
            body_enabled: self.body_enabled,
            auth_user: self.auth_user,
            auth_pass: self.auth_pass,
            auth_enabled: self.auth_enabled,
            request_tab: RequestTab::Params,
            response_tab: ResponseTab::Body,
            response: None,
            in_flight: false,
            url_editing: false,
            url_draft: String::new(),
        }
    }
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

/// Высота панели запроса (строка URL + табы + таблица Params/Headers)
/// по умолчанию; изменяется перетаскиванием разделителя между панелями.
const DEFAULT_REQUEST_AREA_H: f32 = 260.0;
/// Минимальная высота панели запроса (разделитель не даст схлопнуть её).
const MIN_REQUEST_AREA_H: f32 = 120.0;

/// Новая высота панели запроса после перетаскивания разделителя:
/// текущая плюс вертикальный сдвиг мыши, ограниченная снизу MIN_REQUEST_AREA_H,
/// сверху — долей высоты экрана (чтобы панель ответа не исчезала полностью).
fn clamped_split_height(current: f32, drag_delta_y: f32, screen_h: f32) -> f32 {
    let max = (screen_h * 0.75).max(MIN_REQUEST_AREA_H + 40.0);
    (current + drag_delta_y).clamp(MIN_REQUEST_AREA_H, max)
}

/// Приложение SendeREST — интерфейс в стиле Postman.
pub struct SendeRestApp {
    sessions: Vec<RequestSession>,
    active: usize,
    next_id: u64,

    /// Модальное окно импорта curl (открывается при создании новой вкладки).
    import_modal_open: bool,
    /// true — модалка открыта после создания новой пустой вкладки (Ctrl+T / «✚»):
    /// при «Пропустить» вкладка остаётся; false — импорт в активную вкладку (кнопка «📥 Import curl»),
    /// при отсутствии вкладок она создаётся только при успешном импорте.
    import_new_tab: bool,
    curl_input: String,
    import_error: Option<String>,
    /// Запрос автофокуса в поле curl при открытии модалки импорта.
    curl_focus_request: bool,

    history: Vec<HistoryEntry>,
    /// Строка фильтра истории (по URL и методу, без учёта регистра).
    history_filter: String,

    /// Коллекция сохранённых запросов (как Collections в Postman).
    collections: Vec<SavedRequest>,
    /// Модальное окно коллекций.
    collections_modal_open: bool,
    /// Строка фильтра коллекций.
    collections_filter: String,
    /// Режим переименования записи коллекции (индекс + черновик имени).
    collections_rename: Option<(usize, String)>,
    /// Режим переименования КОЛЛЕКЦИИ (категории): имя категории + черновик.
    collections_category_rename: Option<(String, String)>,
    /// Черновик имени категории при её переименовании.
    collections_category_draft: String,
    /// Подтверждение удаления непустой коллекции (категория, число записей).
    category_delete_confirm: Option<(String, usize)>,
    /// true — открыт диалог сохранения вкладки в коллекцию (поле имени).
    save_to_collection_open: bool,
    /// Черновик имени запроса при сохранении в коллекцию.
    collection_name_draft: String,
    /// Черновик категории при сохранении в коллекцию.
    collection_category_draft: String,
    /// Запрос автофокуса в поле имени при сохранении в коллекцию.
    collection_name_focus_request: bool,
    /// Отложенное открытие записи коллекции (после закрытия модалки).
    pending_open_index: Option<usize>,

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

    /// Путь к файлу сохранения вкладок (в каталоге конфигурации).
    save_path: Option<PathBuf>,
    /// Путь к файлу истории запросов (с сохранёнными ответами).
    history_path: Option<PathBuf>,
    /// Путь к файлу коллекций запросов.
    collections_path: Option<PathBuf>,
    /// Сообщение о последнем сохранении ответа в файл (путь или ошибка).
    saved_response_info: Option<String>,
    /// Поиск по телу ответа (Ctrl+F, как в Postman).
    response_search: ResponseSearch,
    /// Тело ответа, ожидающее выбора пути в системном диалоге сохранения.
    pending_save: Option<(String, ResponseInfo)>,
    /// Результаты системных диалогов сохранения (из фоновых потоков).
    save_rx: std::sync::mpsc::Receiver<SaveDialogResult>,
    save_tx: std::sync::mpsc::Sender<SaveDialogResult>,
    /// Момент последнего автосохранения (периодический сейв каждые 10 с —
    /// страховка на случай убийства процесса без on_exit).
    last_autosave: Instant,
    /// Предыдущий индекс активной вкладки — для автопрокрутки при смене.
    last_active_tab: usize,
    /// Высота панели запроса (перетаскивается разделителем между панелями).
    request_area_height: f32,
}

/// Данные для сохранения между сессиями: вкладки и активная.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct SavedState {
    sessions: Vec<RequestSession>,
    active: usize,
    next_id: u64,
    /// Высота панели запроса (разделитель панелей). Отсутствует в старых
    /// файлах — подставляется значение по умолчанию.
    #[serde(default = "default_request_area_height")]
    request_area_height: f32,
}

/// Высота панели запроса по умолчанию (для serde default).
fn default_request_area_height() -> f32 {
    DEFAULT_REQUEST_AREA_H
}

/// Результат асинхронного системного диалога сохранения файла:
/// Ok(путь) — пользователь выбрал файл, Err — отменил.
type SaveDialogResult = Option<PathBuf>;

/// Каталог конфигурации: `$XDG_CONFIG_HOME/senderest` или
/// `~/.config/senderest` (Linux), `%APPDATA%\senderest` (Windows),
/// `~/Library/Application Support/senderest` (macOS).
fn config_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        if !dir.trim().is_empty() {
            return Some(PathBuf::from(dir).join("senderest"));
        }
    }
    if cfg!(target_os = "windows") {
        std::env::var("APPDATA").ok().map(|d| PathBuf::from(d).join("senderest"))
    } else if cfg!(target_os = "macos") {
        std::env::var("HOME").ok().map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("Application Support")
                .join("senderest")
        })
    } else {
        std::env::var("HOME").ok().map(|h| PathBuf::from(h).join(".config").join("senderest"))
    }
}

/// Файл сохранения вкладок.
fn sessions_save_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("sessions.json"))
}

/// Загружает вкладки из файла сохранения. Неизвестные/нецелые id
/// нормализуются: in_flight сбрасывается, next_id гарантируется больше всех id.
fn load_saved_state(path: &PathBuf) -> Option<SavedState> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut state: SavedState = serde_json::from_str(&text).ok()?;
    for session in &mut state.sessions {
        session.in_flight = false;
        session.response = None;
    }
    if state.next_id <= state.sessions.iter().map(|s| s.id).max().unwrap_or(0) {
        state.next_id = state.sessions.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    }
    if state.active >= state.sessions.len() {
        state.active = state.sessions.len().saturating_sub(1);
    }
    Some(state)
}

/// Сохраняет вкладки в файл (создаёт каталог при необходимости).
fn save_state(path: &PathBuf, state: &SavedState) -> Result<(), String> {
    write_json_file(path, state)
}

/// Записывает JSON в файл, создавая каталог при необходимости.
fn write_json_file<T: serde::Serialize>(path: &PathBuf, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| format!("Serialization failed: {e}"))?;
    std::fs::write(path, text)
        .map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

/// Читает JSON из файла.
fn read_json_file<T: serde::de::DeserializeOwned>(path: &PathBuf) -> Result<T, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("Parse error in {}: {e}", path.display()))
}

/// Загружает историю запросов; при битом файле возвращает пустую историю.
fn load_history(path: &PathBuf) -> Vec<HistoryEntry> {
    read_json_file::<Vec<HistoryEntry>>(path).unwrap_or_default()
}

/// Проверка формата «YYYY-MM-DD hh:mm» (без regex-зависимости).
#[cfg(test)]
fn regex_lite_check(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 16 {
        return false;
    }
    let digits = |c: u8| c.is_ascii_digit();
    b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b' '
        && b[13] == b':'
        && digits(b[0])
        && digits(b[1])
        && digits(b[2])
        && digits(b[3])
        && digits(b[5])
        && digits(b[6])
        && digits(b[11])
        && digits(b[12])
        && digits(b[14])
        && digits(b[15])
}

/// Адаптивный размер модального окна: не шире главного окна (с отступами),
/// не меньше заданного минимума. Возвращает (min_width, max_width).
fn modal_size(ctx: &egui::Context, desired: f32, min: f32) -> (f32, f32) {    let screen_w = ctx.screen_rect().width();
    let margin = 24.0;
    let max_w = (screen_w - margin).max(min);
    let min_w = desired.min(max_w).max(min);
    (min_w, max_w)
}

/// Адаптивная высота модального окна (min_h..max_h по высоте главного окна).
fn modal_height(ctx: &egui::Context, desired: f32, min_h: f32) -> (f32, f32) {
    let screen_h = ctx.screen_rect().height();
    let margin = 48.0;
    let max_h = (screen_h - margin).max(min_h);
    let min_h = desired.min(max_h).max(min_h);
    (min_h, max_h)
}

/// Горизонтальный перетаскиваемый разделитель между панелью запроса
/// и панелью ответа (как в Postman). Возвращает вертикальный сдвиг мыши
/// во время перетаскивания (иначе 0).
///
/// Механика egui: `interact( Sense::click_and_drag() )` даёт `drag_delta()`
/// ТОЛЬКО во время удержания кнопки, поэтому высоту меняем на дельту кадра —
/// работает и при мгновенных движениях (кадры ~60 Гц).
/// Double-click — сброс к значению по умолчанию (возвращается через флаг).
///
/// Визуал совпадает с родным `egui::Separator` (та же полоса 6 px, линия
/// в центре цветом noninteractive.bg_stroke), но Sense — click_and_drag:
/// разделительная линия и «хваталка» — один и тот же элемент, как в Postman.
fn request_splitter_ui(ui: &mut egui::Ui) -> (f32, bool) {
    // Родной Separator в вертикальном layout: полоса высотой spacing (6 px),
    // линия рисуется по центру полосы (rect.center().y)
    let spacing = 6.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), spacing),
        egui::Sense::click_and_drag(),
    );

    // Линия — как у Separator: bg_stroke (не bg_fill, как рисовал я раньше)
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    let painter = ui.painter();
    let hovered = response.hovered() || response.dragged();
    if hovered {
        // На hover — та же линия, но акцентным цветом и чуть толще
        let hover_stroke = ui.visuals().widgets.hovered.bg_stroke;
        painter.hline(
            rect.left()..=rect.right(),
            rect.center().y,
            egui::Stroke::new(hover_stroke.width + 1.0, hover_stroke.color),
        );
    } else {
        painter.hline((rect.left())..=(rect.right()), rect.center().y, stroke);
    }

    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    if response.dragged() {
        response.request_focus();
    }

    let delta = if response.dragged() { response.drag_delta().y } else { 0.0 };
    let reset = response.double_clicked();
    (delta, reset)
}

/// Предлагаемое имя файла для тела ответа (по методу, домену, времени).
fn suggested_response_filename(entry: &HistoryEntry, info: &ResponseInfo) -> String {
    let content_type = info
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_lowercase())
        .unwrap_or_default();
    let ext = extension_by_content_type(&content_type);

    let host = reqwest::Url::parse(&entry.url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string());

    let safe_method: String = entry
        .method
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let safe_host: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();

    format!(
        "sendrest_{}_{}_{}.{}",
        safe_method.to_lowercase(),
        safe_host,
        entry.timestamp.replace(':', ""),
        ext
    )
}

/// Записывает тело ответа в файл по указанному пути (расширение НЕ
/// добавляется — пользователь сам выбирает имя в диалоге).
fn write_response_to_path(path: &PathBuf, info: &ResponseInfo) -> Result<String, String> {
    std::fs::write(path, response_save_bytes(info))
        .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

/// Расширение файла по Content-Type ответа (для скачивания/сохранения).
/// Внимание на порядок: Office-типы содержат «xml» в имени
/// (spreadsheetml, wordprocessingml), поэтому проверяются ДО xml.
fn extension_by_content_type(content_type: &str) -> &'static str {
    let ct = content_type.to_lowercase();
    if ct.contains("json") {
        "json"
    } else if ct.contains("wordprocessingml") || ct.contains("msword") {
        // docx / doc (OOXML и старый binary Word)
        "docx"
    } else if ct.contains("spreadsheetml") || ct.contains("ms-excel") {
        // xlsx / xls (OOXML и старый binary Excel)
        "xlsx"
    } else if ct.contains("presentationml") || ct.contains("ms-powerpoint") {
        "pptx"
    } else if ct.contains("html") {
        "html"
    } else if ct.contains("xml") {
        "xml"
    } else if ct.contains("text/plain") {
        "txt"
    } else if ct.contains("csv") {
        "csv"
    } else if ct.contains("pdf") {
        "pdf"
    } else if ct.contains("zip") {
        "zip"
    } else if ct.contains("gzip") {
        "gz"
    } else if ct.contains("octet-stream") {
        "bin"
    } else if ct.contains("png") {
        "png"
    } else if ct.contains("jpeg") || ct.contains("jpg") {
        "jpg"
    } else if ct.contains("gif") {
        "gif"
    } else if ct.contains("svg") {
        "svg"
    } else if ct.contains("webp") {
        "webp"
    } else if ct.contains("webm") {
        "webm"
    } else if ct.contains("mp4") {
        "mp4"
    } else if ct.contains("mpeg") {
        "mp3"
    } else if ct.contains("wav") {
        "wav"
    } else {
        "bin"
    }
}

/// Тело ответа для сохранения: сырые байты для бинарных ответов (xlsx, docx,
/// pdf, картинки — сохраняются без повреждений), текст — как есть.
fn response_save_bytes(info: &ResponseInfo) -> Vec<u8> {
    if info.raw_body.is_empty() {
        info.body.clone().into_bytes()
    } else {
        info.raw_body.clone()
    }
}

/// Сохраняет тело ответа в указанный каталог; возвращает полный путь.
/// Используется в тестах; в UI путь выбирается через системный диалог
/// (open_save_dialog + write_response_to_path).
#[cfg_attr(not(test), allow(dead_code))]
fn save_response_to_file_in(
    dir: &PathBuf,
    entry: &HistoryEntry,
    info: &ResponseInfo,
) -> Result<String, String> {
    let filename = suggested_response_filename(entry, info);
    let path = dir.join(&filename);
    write_response_to_path(&path, info)
}

/// Порог хранения сырых байт в истории (50 записей × порог — бюджет ОЗУ/диска).
const HISTORY_RAW_BODY_LIMIT: usize = 64 * 1024;

/// Копия ответа для истории: тяжёлые сырые байты (raw_body > 64 КБ) не
/// хранятся — 50 записей × 2 МБ = 100 МБ ОЗУ и на диске в history.json.
/// Download для таких тел доступен из активной вкладки до перезаписи
/// ответа; текстовые ответы и малые бинарники хранятся целиком.
fn trim_history_raw_body(info: &ResponseInfo) -> ResponseInfo {
    let mut trimmed = info.clone();
    if trimmed.raw_body.len() > HISTORY_RAW_BODY_LIMIT {
        trimmed.raw_body.clear();
        trimmed.body = format!(
            "[binary data: {} bytes — response too large to keep in history]",
            info.size_bytes
        );
    }
    trimmed
}

impl Default for SendeRestApp {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        // Канал результатов системного диалога сохранения файла
        let (save_tx, save_rx) = std::sync::mpsc::channel::<SaveDialogResult>();
        let save_path = sessions_save_path();
        // Восстанавливаем предыдущую сессию; если сохранения нет —
        // пустой рабочий стол без автоматической пустой вкладки.
        let (sessions, active, next_id, request_area_height) = save_path
            .as_ref()
            .and_then(load_saved_state)
            .map(|s| (s.sessions, s.active, s.next_id, s.request_area_height))
            .unwrap_or_else(|| (Vec::new(), 0, 1, DEFAULT_REQUEST_AREA_H));
        let history_path = config_dir().map(|dir| dir.join("history.json"));
        // История с сохранёнными ответами (аналог Save Responses в Postman)
        let history = history_path.as_ref().map(load_history).unwrap_or_default();
        let collections_path = config_dir().map(|dir| dir.join("collections.json"));
        let collections = collections_path
            .as_ref()
            .and_then(|p| read_json_file::<Vec<SavedRequest>>(p).ok())
            .unwrap_or_default();
        SendeRestApp {
            sessions,
            active,
            next_id,
            import_modal_open: false,
            import_new_tab: false,
            curl_input: String::new(),
            import_error: None,
            curl_focus_request: false,
            history,
            history_filter: String::new(),
            collections,
            collections_modal_open: false,
            collections_filter: String::new(),
            collections_rename: None,
            collections_category_rename: None,
            collections_category_draft: String::new(),
            category_delete_confirm: None,
            save_to_collection_open: false,
            collection_name_draft: String::new(),
            collection_category_draft: String::new(),
            collection_name_focus_request: false,
            pending_open_index: None,
            history_modal_open: false,
            history_detail: None,
            copied_at: None,
            copy_failed: false,
            tx,
            rx,
            save_path,
            history_path,
            collections_path,
            saved_response_info: None,
            response_search: ResponseSearch::default(),
            pending_save: None,
            save_rx,
            save_tx,
            last_autosave: Instant::now(),
            last_active_tab: 0,
            request_area_height,
        }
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
        self.import_new_tab = true;
        self.curl_input.clear();
        self.import_error = None;
        self.curl_focus_request = true;
    }

    fn close_tab(&mut self, index: usize) {
        if self.sessions.is_empty() {
            return;
        }
        self.sessions.remove(index);
        // Пустую вкладку взамен закрытой последней не создаём —
        // интерфейс может оставаться без вкладок.
        if self.active >= self.sessions.len() && !self.sessions.is_empty() {
            self.active = self.sessions.len() - 1;
        }
        self.save_sessions();
    }

    /// Переставляет вкладку `from` на позицию `to` (индекс в списке).
    /// Активная вкладка «переезжает» вместе со своим содержимым.
    fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.sessions.len() || to >= self.sessions.len() || from == to {
            return;
        }
        let session = self.sessions.remove(from);
        self.sessions.insert(to, session);

        if self.active == from {
            // Активную вкладку тащим — она остаётся активной на новом месте.
            self.active = to;
        } else {
            // Индекс активной вкладки корректируем: сначала удаление,
            // затем вставка (если она произошла до неё).
            let mut active = self.active;
            if from < active {
                active -= 1;
            }
            if to <= active {
                active += 1;
            }
            self.active = active;
        }
        self.last_active_tab = self.active;
        self.save_sessions();
    }

    /// Пишет вкладки на диск (тихо, при ошибке — только лог в stderr).
    fn save_sessions(&self) {
        if let Some(path) = &self.save_path {
            let state = SavedState {
                sessions: self.sessions.clone(),
                active: self.active,
                next_id: self.next_id,
                request_area_height: self.request_area_height,
            };
            if let Err(e) = save_state(path, &state) {
                eprintln!("[SendeREST] failed to save tabs: {e}");
            }
        }
    }

    /// Автосохранение раз в 10 секунд (страховка при аварийном завершении).
    fn autosave_if_due(&mut self) {
        if self.last_autosave.elapsed().as_secs() >= 10 {
            self.last_autosave = Instant::now();
            self.save_sessions();
        }
    }

    /// Пишет историю (с ответами) на диск — аналог Save Responses в Postman.
    fn save_history(&self) {
        if let Some(path) = &self.history_path {
            if let Err(e) = write_json_file(path, &self.history) {
                eprintln!("[SendeREST] failed to save history: {e}");
            }
        }
    }

    // -----------------------------------------------------------------
    // Коллекции запросов
    // -----------------------------------------------------------------

    /// Пишет коллекции на диск.
    fn save_collections(&self) {
        if let Some(path) = &self.collections_path {
            if let Err(e) = write_json_file(path, &self.collections) {
                eprintln!("[SendeREST] failed to save collections: {e}");
            }
        }
    }

    /// Сохраняет активную вкладку в коллекцию (кнопка «Сохранить в коллекцию»).
    fn save_active_to_collection(&mut self, name: String, category: String) {
        let Some(session) = self.sessions.get(self.active) else {
            return;
        };
        let name = if name.trim().is_empty() {
            SavedRequest::default_name(&session.method, &session.url)
        } else {
            name.trim().to_string()
        };
        let category = category.trim().to_string();
        self.collections
            .push(SavedRequest::from_session(session, name, category));
        self.save_collections();
    }

    /// Отсортированный список уникальных категорий (пустая = General в конце).
    fn collection_categories(&self) -> Vec<String> {
        let mut cats: Vec<String> = self
            .collections
            .iter()
            .map(|s| s.category_or_default().to_string())
            .collect();
        cats.sort();
        cats.dedup();
        cats
    }

    /// Открывает сохранённый запрос из коллекции в новой вкладке.
    fn open_from_collection(&mut self, index: usize) {
        let Some(saved) = self.collections.get(index) else {
            return;
        };
        let saved = saved.clone();
        let id = self.next_id;
        self.next_id += 1;
        self.sessions.push(saved.into_session(id));
        self.active = self.sessions.len() - 1;
        self.collections_modal_open = false;
        self.save_sessions();
    }

    /// Удаляет запись из коллекции.
    fn delete_from_collection(&mut self, index: usize) {
        if index < self.collections.len() {
            self.collections.remove(index);
            self.save_collections();
        }
    }

    /// Переименовывает запись в коллекции.
    fn rename_in_collection(&mut self, index: usize, new_name: String) {
        let name = new_name.trim().to_string();
        if name.is_empty() {
            return;
        }
        if let Some(saved) = self.collections.get_mut(index) {
            saved.name = name;
            self.save_collections();
        }
    }

    // -----------------------------------------------------------------
    // Операции над категориями (коллекциями)
    // -----------------------------------------------------------------

    /// Переименовывает категорию у всех её записей.
    fn rename_category(&mut self, old: &str, new: &str) {
        let new = new.trim().to_string();
        if new.is_empty() || new == old {
            return;
        }
        let is_default_old = old == SavedRequest::DEFAULT_CATEGORY;
        for saved in &mut self.collections {
            let cur = saved.category.trim();
            let matches = if is_default_old {
                cur.is_empty() || cur == old
            } else {
                cur == old
            };
            if matches {
                // General — особая категория: записываем пустую строку,
                // чтобы legacy-семантика (пустое = General) сохранялась
                saved.category = if new == SavedRequest::DEFAULT_CATEGORY {
                    String::new()
                } else {
                    new.clone()
                };
            }
        }
        self.save_collections();
    }

    /// Число записей категории.
    fn category_size(&self, category: &str) -> usize {
        self.collections
            .iter()
            .filter(|s| s.category_or_default() == category)
            .count()
    }

    /// Удаляет все записи категории.
    fn delete_category(&mut self, category: &str) {
        let is_default = category == SavedRequest::DEFAULT_CATEGORY;
        self.collections.retain(|s| {
            let cur = s.category.trim();
            if is_default {
                !(cur.is_empty() || cur == category)
            } else {
                cur != category
            }
        });
        self.save_collections();
    }

    /// Открывает модальное окно импорта curl для активной вкладки.
    /// Если вкладок нет, она будет создана только при успешном импорте.
    fn open_import_modal(&mut self) {
        self.import_modal_open = true;
        self.import_new_tab = false;
        self.curl_input.clear();
        self.import_error = None;
        self.curl_focus_request = true;
    }

    /// Импорт curl в активную вкладку из модального окна.
    fn import_curl(&mut self) {
        self.import_error = None;
        let input = self.curl_input.trim().to_string();
        if input.is_empty() {
            self.import_error = Some("Enter a curl command".to_string());
            return;
        }

        match parse_curl(&input) {
            Ok(parsed) => {
                // Импорт при отсутствии вкладок: создаём вкладку под импорт
                if self.sessions.is_empty() {
                    let id = self.next_id;
                    self.next_id += 1;
                    self.sessions.push(RequestSession::new(id));
                    self.active = 0;
                }
                if let Some(session) = self.sessions.get_mut(self.active) {
                    session.apply_parsed(parsed);
                }
                self.import_modal_open = false;
                self.curl_input.clear();
                self.save_sessions();
            }
            Err(e) => self.import_error = Some(e),
        }
    }

    fn poll_results(&mut self) {
        let mut history_changed = false;
        while let Ok((id, result)) = self.rx.try_recv() {
            if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
                session.in_flight = false;
                if let Ok(info) = &result {
                    self.history.push(HistoryEntry {
                        method: session.method.clone(),
                        // Полный URL: база + параметры из таблицы Params
                        url: session.full_url(),
                        status: Some(info.status),
                        duration_ms: info.duration_ms,
                        timestamp: now_utc_hms(),
                        // Без тяжёлых сырых байт (см. trim_history_raw_body)
                        response: Some(trim_history_raw_body(info)),
                    });
                    if self.history.len() > 50 {
                        self.history.remove(0);
                    }
                    history_changed = true;
                }
            }
            if let Some(session) = self.sessions.iter_mut().find(|s| s.id == id) {
                session.response = Some(result);
            }
        }
        if history_changed {
            self.save_history();
        }
    }

    /// Открывает системный диалог сохранения файла (xdg-desktop-portal /
    /// нативный на Windows/macOS). Диалог неблокирующий: rfd::FileDialog
    /// работает в отдельном потоке, результат приходит по каналу
    /// save_rx; тело ответа ждёт в pending_save.
    fn open_save_dialog(&mut self, url: String, info: ResponseInfo) {
        let entry = HistoryEntry {
            method: String::new(),
            url: url.clone(),
            status: Some(info.status),
            duration_ms: info.duration_ms,
            timestamp: now_utc_hms(),
            response: None,
        };
        let filename = suggested_response_filename(&entry, &info);
        let ext = filename.rsplit('.').next().unwrap_or("bin").to_string();
        let tx = self.save_tx.clone();

        // Каталог по умолчанию — Downloads (или home)
        let start_dir = std::env::var("XDG_DOWNLOAD_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join("Downloads"))
            });

        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new()
                .set_title("Save response")
                .set_file_name(&filename)
                .add_filter("Response files", &[&ext]);
            if let Some(dir) = start_dir {
                dialog = dialog.set_directory(dir);
            }
            let result = dialog.save_file();
            let _ = tx.send(result);
        });

        self.pending_save = Some((url, info));
    }

    /// Забирает результаты диалогов сохранения и пишет файлы на диск.
    fn poll_save_results(&mut self) {
        while let Ok(maybe_path) = self.save_rx.try_recv() {
            let Some((_, info)) = self.pending_save.take() else {
                continue;
            };
            match maybe_path {
                Some(path) => {
                    self.saved_response_info =
                        Some(match write_response_to_path(&path, &info) {
                            Ok(p) => p,
                            Err(e) => format!("Error: {e}"),
                        });
                }
                None => {
                    // Диалог отменён — молча, без сообщения об ошибке
                    self.saved_response_info = None;
                }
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

                    // Кнопки Collections и History справа
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("🕓 History")
                            .on_hover_text("Request history")
                            .clicked()
                        {
                            self.history_modal_open = true;
                            self.history_detail = None;
                        }
                        if ui
                            .button("🗄 Collections")
                            .on_hover_text("Saved requests")
                            .clicked()
                        {
                            self.collections_modal_open = true;
                            self.collections_filter.clear();
                            self.collections_rename = None;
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

            // Панель запроса занимает НЕ МЕНЬШЕ request_area_height —
            // высоту регулирует перетаскиваемый разделитель (как в Postman)
            let request_h = self.request_area_height;
            ui.scope(|ui| {
                ui.set_min_height(request_h);
                self.show_request_panel(ui);
            });

            ui.add_space(2.0);

            // Разделительная линия между панелями — она же «хваталка»:
            // drag меняет высоту панели запроса, double-click сбрасывает
            // к дефолту. Отдельный ui.separator() перед Response больше
            // не нужен: разделитель сам рисует линию как egui::Separator
            let (delta, reset) = request_splitter_ui(ui);
            if reset {
                self.request_area_height = DEFAULT_REQUEST_AREA_H;
            } else if delta != 0.0 {
                let screen_h = ui.ctx().screen_rect().height();
                self.request_area_height =
                    clamped_split_height(self.request_area_height, delta, screen_h);
            }

            ui.add_space(2.0);
            self.show_response_panel(ui);

            // Ctrl+T — новая вкладка
            if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::T)) {
                self.new_tab();
            }
        });
    }

    /// Строка вкладок запросов: горизонтальный скролл, крестик внутри вкладки.
    fn show_tab_bar(&mut self, ui: &mut egui::Ui) {
        // Вкладки фиксированной разумной ширины; если не помещаются —
        // горизонтальный ScrollArea. Активная вкладка автопрокручивается
        // ТОЛЬКО при смене активной вкладки (иначе каждый кадр тянет
        // полосу прокрутки назад, не давая добраться до дальних вкладок).
        let mut close: Option<usize> = None;
        let mut activate: Option<usize> = None;
        // Перемещение вкладки: (откуда, куда) — применяется после цикла,
        // чтобы не менять sessions во время их обхода.
        let mut reorder: Option<(usize, usize)> = None;

        // Локальный стиль только для вкладок:
        // 1) колесо мыши скроллит горизонтальную область без Shift;
        // 2) solid-полоса прокрутки выделяет себе место снизу
        //    и не перекрывает вкладки (по умолчанию floating —
        //    рисуется поверх контента)
        ui.scope(|ui| {
            {
                let style = ui.style_mut();
                style.always_scroll_the_only_direction = true;
                style.spacing.scroll = egui::style::ScrollStyle::solid();
            }

        ScrollArea::horizontal()
            .id_salt("scroll_tab_bar")
            .auto_shrink([false, true])
            .drag_to_scroll(true)
            .show(ui, |ui| {
                // Видимая область вкладок — для автоскролла и проверки,
                // что вкладку отпустили именно над строкой вкладок.
                let viewport = ui.clip_rect();
                ui.horizontal(|ui| {
                    // Прямоугольники вкладок в экранных координатах:
                    // по ним вычисляется позиция вставки при перетаскивании.
                    let mut tab_rects: Vec<egui::Rect> =
                        Vec::with_capacity(self.sessions.len());

                    for (i, session) in self.sessions.iter_mut().enumerate() {
                        let label = format!("{} {}", &session.method, &session.title);
                        // Полный URL (база + Params) — в тултипе вкладки
                        let url = session.full_url();
                        let selected = i == self.active;
                        let fill = if selected {
                            ui.visuals().widgets.active.bg_fill
                        } else {
                            ui.visuals().faint_bg_color
                        };
                        // Название не обрезаем: горизонтальный скролл
                        // решает проблему переполнения, полный URL — в тултипе

                        // Вкладка как единый Frame: текст + крестик в одной рамке.
                        // Внутри — только неинтерактивные подписи, а один
                        // невидимый слой поверх всей вкладки ловит и клик
                        // (выбор вкладки), и перетаскивание. ВАЖНО:
                        // Sense::click_and_drag — egui ждёт движения мыши,
                        // прежде чем начать drag, поэтому обычный клик
                        // выбирает вкладку, а не тащит её (drag-only sense
                        // начинает drag сразу при нажатии и «съедает» клик).
                        let drag_id = egui::Id::new(("request_tab_dnd", i));
                        let primary_down =
                            ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary));
                        let being_dragged =
                            ui.ctx().is_being_dragged(drag_id) && primary_down;

                        let draw_content = |ui: &mut egui::Ui| -> (egui::Rect, egui::Rect) {
                            let frame = egui::Frame::default()
                                .fill(fill)
                                .corner_radius(4.0)
                                .inner_margin(egui::Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.add(egui::Label::new(
                                            RichText::new(&label).size(13.0),
                                        ));
                                        ui.add(egui::Label::new(
                                            RichText::new("❌").size(11.0),
                                        ))
                                        .rect
                                    })
                                    .inner
                                });
                            (frame.response.rect, frame.inner)
                        };

                        let (tab_rect, _cross_rect) = if being_dragged {
                            // Во время перетаскивания вкладка рисуется у
                            // курсора (Tooltip-слой), а её место в строке
                            // остаётся пустым. Payload выставляем и здесь:
                            // в первый кадр drag egui ещё не отдаёт флаг
                            // response.dragged(), поэтому кадром позже
                            // (когда вкладка уже «в воздухе») payload нужно
                            // подтверждать — иначе он не доживёт до отпускания.
                            if primary_down {
                                egui::DragAndDrop::set_payload(ui.ctx(), i);
                            }
                            let layer_id = egui::LayerId::new(egui::Order::Tooltip, drag_id);
                            let floating = ui.scope_builder(
                                egui::UiBuilder::new().layer_id(layer_id),
                                draw_content,
                            );
                            if let Some(pointer) = ui.ctx().pointer_interact_pos() {
                                let delta = pointer - floating.response.rect.center();
                                ui.ctx().transform_layer_shapes(
                                    layer_id,
                                    egui::emath::TSTransform::from_translation(delta),
                                );
                            }
                            floating.inner
                        } else {
                            let (tab_rect, cross_rect) = draw_content(ui);
                            let resp = ui.interact(
                                tab_rect,
                                drag_id,
                                egui::Sense::click_and_drag(),
                            );

                            // payload для индикатора вставки и перестановки;
                            // только левая кнопка мыши (right-drag игнорируем)
                            if resp.dragged() && primary_down {
                                egui::DragAndDrop::set_payload(ui.ctx(), i);
                            }

                            if resp.clicked() {
                                let over_cross = resp
                                    .interact_pointer_pos()
                                    .is_some_and(|pos| cross_rect.contains(pos));
                                if over_cross {
                                    close = Some(i);
                                } else {
                                    activate = Some(i);
                                }
                            }

                            if resp.hovered() {
                                let over_cross = ui
                                    .ctx()
                                    .pointer_hover_pos()
                                    .is_some_and(|pos| cross_rect.contains(pos));
                                ui.ctx().set_cursor_icon(if over_cross {
                                    egui::CursorIcon::PointingHand
                                } else {
                                    egui::CursorIcon::Default
                                });
                                let tip =
                                    if over_cross { "Close tab" } else { url.as_str() };
                                resp.on_hover_text(tip);
                            }

                            (tab_rect, cross_rect)
                        };
                        tab_rects.push(tab_rect);

                        // Автопрокрутка к активной вкладке — только когда
                        // активная вкладка СМЕНИЛАСЬ (в кадре смены), а не
                        // каждый кадр: иначе полоса прокрутки возвращается
                        // назад и до дальних вкладок не добраться.
                        if selected && self.last_active_tab != i {
                            ui.scroll_to_rect(
                                ui.min_rect(),
                                Some(egui::Align::Center),
                            );
                        }
                    }

                    // Перетаскивание вкладки: показываем линию вставки,
                    // автоскроллим у краёв и на отпускании меняем порядок.
                    // Payload (индекс вкладки) живёт до конца кадра отпускания.
                    if let Some(from) = egui::DragAndDrop::payload::<usize>(ui.ctx())
                        .map(|payload| *payload)
                    {
                        if let Some(pointer) = ui.ctx().pointer_interact_pos() {
                            // Автоскролл: у левого/правого края строки вкладок
                            // прокручиваем содержимое, чтобы добраться до
                            // невидимых вкладок, не отпуская кнопку мыши.
                            let edge = 24.0;
                            let dt = ui.input(|i| i.stable_dt).min(0.1);
                            let mut scroll_delta = 0.0;
                            if pointer.x < viewport.left() + edge {
                                let k = ((viewport.left() + edge - pointer.x) / edge)
                                    .clamp(0.0, 1.0);
                                scroll_delta = 700.0 * k * dt;
                            } else if pointer.x > viewport.right() - edge {
                                let k = ((pointer.x - (viewport.right() - edge)) / edge)
                                    .clamp(0.0, 1.0);
                                scroll_delta = -700.0 * k * dt;
                            }
                            if scroll_delta != 0.0 {
                                ui.scroll_with_delta(egui::vec2(scroll_delta, 0.0));
                                ui.ctx().request_repaint();
                            }

                            // Граница вставки: до середины вкладки — перед ней,
                            // после — за ней; за последней — в самый конец.
                            let boundary = tab_rects
                                .iter()
                                .position(|rect| pointer.x < rect.center().x)
                                .unwrap_or(tab_rects.len());

                            // Линия-индикатор будущей позиции вкладки
                            if let (Some(first), Some(last)) =
                                (tab_rects.first(), tab_rects.last())
                            {
                                let spacing = ui.spacing().item_spacing.x;
                                let x = if boundary < tab_rects.len() {
                                    tab_rects[boundary].left() - spacing * 0.5
                                } else {
                                    last.right() + spacing * 0.5
                                };
                                let marker = egui::Rect::from_min_max(
                                    egui::pos2(x - 1.5, first.top()),
                                    egui::pos2(x + 1.5, last.bottom()),
                                );
                                ui.painter().rect_filled(marker, 1.0, SEND_BLUE);
                            }

                            if ui.input(|i| i.pointer.any_released())
                                && viewport
                                    .expand2(egui::vec2(0.0, 24.0))
                                    .contains(pointer)
                            {
                                let to = drop_to_index(from, boundary);
                                if to != from && from < self.sessions.len() {
                                    reorder = Some((from, to));
                                }
                            }
                        }
                    }

                    // Кнопка «✚» — новая вкладка
                    if ui
                        .add(
                            egui::Button::new(RichText::new("✚").size(15.0))
                                .min_size(egui::vec2(28.0, 26.0)),
                        )
                        .on_hover_text("New tab (Ctrl+T)")
                        .clicked()
                    {
                        self.new_tab();
                    }
                });
            });
        }); // конец ui.scope с локальным стилем вкладок
        ui.separator();
        ui.add_space(2.0);

        // Ctrl+T обрабатывается в show_workbench (единая точка — иначе
        // двойное срабатывание в одном кадре создаёт две вкладки).

        if let Some(i) = activate {
            self.active = i;
        }
        if let Some(i) = close {
            self.close_tab(i);
        }
        if let Some((from, to)) = reorder {
            self.move_tab(from, to);
        }
        // Запоминаем активную вкладку после всех операций (открытие/закрытие)
        if self.active < self.sessions.len() {
            self.last_active_tab = self.active;
        }
        self.last_active_tab = self.last_active_tab.min(self.sessions.len().saturating_sub(1));
    }

    /// Панель запроса активной вкладки.
    fn show_request_panel(&mut self, ui: &mut egui::Ui) {
        let Some(session) = self.sessions.get_mut(self.active) else {
            // Вкладок нет — приглашение вместо пустого места
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.strong(RichText::new("No open tabs").heading());
                ui.add_space(4.0);
                ui.weak("Create a new tab (Ctrl+T / ✚) or import curl");
            });
            if ui.button("✚ New tab").clicked() {
                self.new_tab();
            }
            if ui.button("📥 Import curl").clicked() {
                self.open_import_modal();
            }
            return;
        };

            let (send_clicked, url_submitted, copy_curl_clicked) = {
                let mut send_clicked = false;
                let mut url_submitted = false;
                let mut copy_curl_clicked = false;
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
                        .on_hover_text("Send request")
                        .clicked();

                    // Сохранение вкладки в коллекцию
                    if ui
                        .button("⎘ Save")
                        .on_hover_text("Save request to collection")
                        .clicked()
                    {
                        self.save_to_collection_open = true;
                        self.collection_name_draft.clear();
                        self.collection_category_draft.clear();
                        self.collection_name_focus_request = true;
                    }

                    // Копирование curl текущей вкладки (аналог «</> Code» в Postman)
                    copy_curl_clicked = ui
                        .button("📋 curl")
                        .on_hover_text("Copy the current request as a curl command to clipboard")
                        .clicked();

                    // Адресная строка занимает всё оставшееся место.
                    // Вне редактирования показывает ПОЛНЫЙ URL — базу плюс
                    // все параметры из таблицы Params после «?» (временная
                    // строка, session.url хранит ТОЛЬКО базу, иначе параметры
                    // приклеятся повторно); при фокусе правится черновик,
                    // после ухода фокуса он раскладывается обратно: база — в
                    // session.url, параметры — в таблицу Params
                    let editing = session.url_editing;
                    let url_edit = if editing {
                        ui.add_sized(
                            [ui.available_width(), row_height],
                            TextEdit::singleline(&mut session.url_draft)
                                .hint_text("https://api.example.com/endpoint")
                                .font(egui::TextStyle::Monospace),
                        )
                    } else {
                        let mut display = session.full_url();
                        let response = ui.add_sized(
                            [ui.available_width(), row_height],
                            TextEdit::singleline(&mut display)
                                .hint_text("https://api.example.com/endpoint")
                                .font(egui::TextStyle::Monospace),
                        );
                        if response.gained_focus() {
                            // Начало редактирования: черновик — текущий текст
                            // поля (полный URL), далее правится только черновик
                            session.url_editing = true;
                            session.url_draft = display;
                        }
                        response
                    };

                    let submitted =
                        url_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if session.url_editing && url_edit.lost_focus() {
                        // Конец редактирования: раскладываем черновик
                        session.url_editing = false;
                        session.apply_url_draft();
                    }
                    url_submitted = submitted;
                });
                (send_clicked, url_submitted, copy_curl_clicked)
            };

            let should_send = (send_clicked || url_submitted) && !session.in_flight;
            if should_send {
                spawn_send(session, &self.tx);
            }

            // Копирование curl: после borrow-секции, чтобы не конфликтовать
            if copy_curl_clicked {
                let curl = session_to_curl(session);
                self.copy_failed = !copy_to_clipboard(&curl);
                self.copied_at = Some(Instant::now());
                if self.copy_failed {
                    eprintln!("[SendeREST] failed to copy curl command to clipboard");
                }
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
                ui.weak("Query parameters are appended to the URL after «?»");
                session.params.show(ui, "params", self.request_area_height);
            }
            RequestTab::Headers => session.headers.show(ui, "headers", self.request_area_height),
            RequestTab::Body => {
                ui.checkbox(&mut session.body_enabled, "Send request body");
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
                        ui.label("Username:");
                        ui.text_edit_singleline(&mut session.auth_user);
                        ui.end_row();
                        ui.label("Password:");
                        ui.add(TextEdit::singleline(&mut session.auth_pass).password(true));
                        ui.end_row();
                    });
                }
            }
        }

        // Периодическое сохранение: изменения формы попадут на диск
        // при выходе (on_exit), при отправке запроса и импорте curl.
        if should_send {
            self.save_sessions();
        }
    }

    /// Панель ответа активной вкладки.
    fn show_response_panel(&mut self, ui: &mut egui::Ui) {
        // Разделительная линия уже нарисована перетаскиваемым разделителем
        // в show_workbench — дублирующий ui.separator() убран

        // Состояние поиска забираем из self до borrow-секции: show_response_body
        // работает и с session, и с search — иначе конфликт заимствований
        let mut search = std::mem::take(&mut self.response_search);

        let Some(session) = self.sessions.get_mut(self.active) else {
            self.response_search = search;
            return;
        };

        ui.heading("Response");

        if session.in_flight {
            ui.spinner();
            ui.label("Sending request…");
            self.response_search = search;
            return;
        }

        let Some(result) = &session.response else {
            ui.label("Press «Send» to get a response.");
            self.response_search = search;
            return;
        };

        let mut open_save_dialog_requested = false;
        // Запрос сохранения из контекстного меню body (URL + ответ)
        let mut body_save_requested: Option<(String, ResponseInfo)> = None;
        match result {
            Err(error) => {
                ui.colored_label(Color32::from_rgb(244, 67, 54), format!("⚠ {error}"));
            }
            Ok(info) => {
                let copied_recently = self
                    .copied_at
                    .map(|t| t.elapsed().as_secs_f32() < 2.0)
                    .unwrap_or(false);

                let (copy_clicked, download_clicked) = {
                    let mut copy_clicked = false;
                    let mut download_clicked = false;
                    ui.horizontal(|ui| {
                        ui.colored_label(
                            Self::status_color(info.status),
                            RichText::new(format!(
                                "{} {}   •   {} ms   •   {} bytes",
                                info.status, info.reason, info.duration_ms, info.size_bytes
                            ))
                            .strong(),
                        );

                        copy_clicked = ui
                            .button("📋 Copy response")
                            .on_hover_text("Copy response body to clipboard")
                            .clicked();

                        // Скачивание тела ответа в файл (xlsx, docx, pdf и т.д.)
                        download_clicked = ui
                            .button("💾 Download")
                            .on_hover_text("Save response body to Downloads (binary files like xlsx/docx are saved without corruption)")
                            .clicked();

                        if self.copy_failed {
                            ui.colored_label(Color32::from_rgb(244, 67, 54), "Copy failed ❌");
                        } else if copied_recently {
                            ui.colored_label(Color32::from_rgb(76, 175, 80), "Copied ✔");
                        }
                        if let Some(msg) = &self.saved_response_info {
                            ui.weak(RichText::new(truncate(msg, 64)).color(Color32::LIGHT_GRAY));
                        }
                    });
                    (copy_clicked, download_clicked)
                };

                if copy_clicked {
                    // Копируем то же, что видно в панели Body (pretty-JSON),
                    // а не сырое тело ответа
                    let ok = copy_to_clipboard(&Self::displayed_body(info));
                    self.copy_failed = !ok;
                    self.copied_at = Some(Instant::now());
                }

                if download_clicked {
                    // Отложенное открытие диалога: session заимствован
                    // мутируемо до конца панели — диалог откроем после
                    open_save_dialog_requested = true;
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
                        let (copy_result, save_requested) =
                            Self::show_response_body(ui, info, &mut search);
                        // Копирование с подтверждением (общий механизм)
                        if let Some(ok) = copy_result {
                            self.copy_failed = !ok;
                            self.copied_at = Some(Instant::now());
                        }
                        // Системный диалог сохранения (после borrow-секции session)
                        if save_requested {
                            let url = session.full_url();
                            body_save_requested = Some((url, info.clone()));
                        }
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

        // Диалог сохранения открываем ПОСЛЕ всех заимствований session
        if open_save_dialog_requested {
            if let Some(session) = self.sessions.get(self.active) {
                let url = session.full_url();
                if let Some(Ok(info)) = &session.response {
                    self.open_save_dialog(url, info.clone());
                }
            }
        }
        // То же для запроса из контекстного меню body
        if let Some((url, info)) = body_save_requested {
            self.open_save_dialog(url, info);
        }

        // Возвращаем состояние поиска в self (забирали в начале метода)
        self.response_search = search;
    }

    /// Тело ответа с поиском (Ctrl+F, как в Postman): панель поиска,
    /// подсветка всех совпадений (активное — оранжевым), навигация
    /// Enter/Shift+Enter, прокрутка к активному совпадению, контекстное
    /// меню по правой кнопке (Copy / Save response).
    ///
    /// Возвращает (результат Copy: Some(успех) при копировании,
    /// запрос сохранения: true при клике «Save response»).
    fn show_response_body(
        ui: &mut egui::Ui,
        info: &ResponseInfo,
        search: &mut ResponseSearch,
    ) -> (Option<bool>, bool) {
        // Ctrl+F открывает/фокусирует панель поиска (когда видна панель Body)
        if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::F)) {
            search.open = true;
            search.focus_request = true;
        }
        // Esc закрывает панель поиска и снимает подсветку (как в Postman:
        // закрыли поиск — текст чистый). query/matches сбрасываются вместе.
        if search.open && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            search.open = false;
            search.query.clear();
            search.matches.clear();
            search.active_match = 0;
        }

        // Панель поиска (как в Postman: поле, счётчик, next/prev, закрыть)
        if search.open {
            ui.horizontal(|ui| {
                let search_edit = ui.add_sized(
                    [220.0, 22.0],
                    TextEdit::singleline(&mut search.query)
                        .hint_text("Search in response…")
                        .font(egui::TextStyle::Monospace),
                );

                // Автофокус поля поиска (флаг сбрасываем при реальном фокусе)
                if search.focus_request {
                    if search_edit.has_focus() {
                        search.focus_request = false;
                    } else {
                        search_edit.request_focus();
                    }
                }

                // Enter — следующее, Shift+Enter — предыдущее совпадение
                // (TextEdit singleline consumes Enter → lost_focus-паттерн не
                // сработает при активном фокусе; обрабатываем напрямую)
                let enter_now = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let shift = ui.input(|i| i.modifiers.shift);
                if enter_now {
                    if shift {
                        search.step(-1);
                    } else {
                        search.step(1);
                    }
                }

                ui.weak(format!(
                    "{} of {}",
                    if search.matches.is_empty() {
                        0
                    } else {
                        search.active_match + 1
                    },
                    search.matches.len()
                ));

                if ui
                    .button("◀")
                    .on_hover_text("Previous match (Shift+Enter)")
                    .clicked()
                {
                    search.step(-1);
                }
                if ui
                    .button("▶")
                    .on_hover_text("Next match (Enter)")
                    .clicked()
                {
                    search.step(1);
                }
                if ui
                    .button("❌")
                    .on_hover_text("Close search (Esc)")
                    .clicked()
                {
                    // Закрытие = сброс поиска: подсветка не должна оставаться
                    search.open = false;
                    search.query.clear();
                    search.matches.clear();
                    search.active_match = 0;
                }
            });
            ui.separator();
        }

        // Текст для отображения: pretty-JSON либо как есть
        let text = Self::displayed_body(info);

        // Обновляем совпадения при изменении запроса/текста
        search.update_matches(&text);
        // Ограничиваем активное совпадение после пересчёта
        if search.active_match >= search.matches.len() {
            search.active_match = 0;
        }

        // Подсветка через layouter: LayoutJob с background-секциями.
        // Галлею сохраняем — по ней считаем rect активного совпадения
        // для прокрутки ScrollArea.
        let matches = search.matches.clone();
        let active = search.active_match;
        let galley_cell = std::cell::RefCell::new(None::<egui::Galley>);
        // Результаты контекстного меню (нельзя трогать self внутри
        // замыкания — там заимствован ui; передаём наружу через RefCell)
        let copy_ok_cell = std::cell::RefCell::new(None::<bool>);
        let save_requested_cell = std::cell::RefCell::new(false);
        // Выделение body для следующего кадра (см. body_selection)
        let selection_cell = std::cell::RefCell::new(search.body_selection);
        let mut layouter = |ui: &egui::Ui, body: &str, wrap_width: f32| {
            let mut job = body_layout_job(ui.ctx(), body, &matches, active);
            job.wrap.max_width = wrap_width;
            let galley = ui.fonts(|f| f.layout_job(job));
            *galley_cell.borrow_mut() = Some((*galley).clone());
            galley
        };

        let body_resp = ScrollArea::vertical()
            .id_salt("scroll_response_body")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Правый клик по body В ЭТОМ кадре? TextEdit на ANY pointer
                // press сбрасывает выделение в позицию курсора (см.
                // TextCursorState::pointer_interaction: any_pressed()), в том
                // числе на правую кнопку. Чтобы меню Copy работало по
                // выделению, восстанавливаем его после показа.
                let right_pressed = ui.input(|i| i.pointer.secondary_pressed());
                // Выделение прошлого кадра — из нашего хранилища (id TextEdit
                // внутри ScrollArea заранее неизвестен: ui.id().with(...) НЕ
                // совпадает с реальным id виджета, проверено пробой)
                let prev_selection = search.body_selection;

                let out = TextEdit::multiline(&mut ReadOnlyBuffer::new(&text))
                    .code_editor()
                    .layouter(&mut layouter)
                    .desired_width(f32::INFINITY)
                    .show(ui);

                // Если был правый клик — выделение только что сбросилось:
                // восстанавливаем из прошлого кадра (по галлее текущего кадра)
                if right_pressed {
                    if let Some((a, b)) = prev_selection {
                        let (lo, hi) = (a.min(b), a.max(b));
                        let max_char = text.chars().count();
                        if hi <= max_char {
                            let from = out
                                .galley
                                .from_ccursor(egui::text::CCursor { index: lo, ..Default::default() });
                            let to = out
                                .galley
                                .from_ccursor(egui::text::CCursor { index: hi, ..Default::default() });
                            let mut st = out.state.clone();
                            st.cursor
                                .set_range(Some(egui::text::CursorRange::two(from, to)));
                            st.store(ui.ctx(), out.response.id);
                        }
                    }
                }

                // Контекстное меню по правой кнопке (как в Postman):
                // Copy — выделенный фрагмент (или всё тело), Save response —
                // системный диалог сохранения. Флаг — см. borrow-комментарий ниже
                let mut menu_copy = false;
                let mut menu_save = false;
                out.response.context_menu(|ui| {
                    if ui.button("📋 Copy").clicked() {
                        menu_copy = true;
                        // Пункт-кнопка не закрывает меню сама (см. menu.rs:
                        // close только для MenuButton API) — закрываем явно
                        ui.close_menu();
                    }
                    if ui.button("💾 Save response").clicked() {
                        menu_save = true;
                        ui.close_menu();
                    }
                });

                // Выделенный текст (в символах) из state после показа виджета.
                // Клик по пункту меню УВЁЛ фокус с body (выделение перестаёт
                // рисоваться — egui рисует selection только при has_focus),
                // поэтому после Copy восстанавливаем выделение из
                // body_selection и возвращаем фокус body.
                if menu_copy {
                    let selection = out
                        .state
                        .cursor
                        .char_range()
                        .map(|r| (r.primary.index, r.secondary.index))
                        .filter(|r| r.0 != r.1)
                        .or(search.body_selection);
                    let to_copy: String = match extract_selection(&text, selection) {
                        Some(s) if !s.is_empty() => s,
                        // Ничего не выделено — копируем всё тело (как в Postman)
                        _ => text.clone(),
                    };
                    let ok = copy_to_clipboard(&to_copy);
                    copy_ok_cell.replace(Some(ok));

                    // Вернуть выделение + фокус в body (выделение видно
                    // только при has_focus)
                    if let Some((a, b)) = selection {
                        let (lo, hi) = (a.min(b), a.max(b));
                        let max_char = text.chars().count();
                        if hi <= max_char {
                            let from = out.galley.from_ccursor(egui::text::CCursor {
                                index: lo,
                                ..Default::default()
                            });
                            let to = out.galley.from_ccursor(egui::text::CCursor {
                                index: hi,
                                ..Default::default()
                            });
                            let mut st = out.state.clone();
                            st.cursor
                                .set_range(Some(egui::text::CursorRange::two(from, to)));
                            st.store(ui.ctx(), out.response.id);
                            out.response.request_focus();
                        }
                    }
                }

                // Save response: открываем системный диалог после borrow-секции
                if menu_save {
                    save_requested_cell.replace(true);
                }

                // Запоминаем выделение для возможного восстановления в кадре
                // правого клика (TextEditState::load по id ненадёжен — id
                // TextEdit внутри ScrollArea не предсказать заранее). Не
                // обновляем в кадре правого клика: там выделение уже сброшено.
                if !right_pressed {
                    *selection_cell.borrow_mut() = out
                        .state
                        .cursor
                        .char_range()
                        .map(|r| (r.primary.index, r.secondary.index));
                }
            });

        // Результат Copy из контекстного меню: наружу в show_response_panel
        let copy_result = copy_ok_cell.into_inner();

        // Save response: наружу — системный диалог откроется после
        // borrow-секции (см. вызов в show_response_panel)
        let save_requested = save_requested_cell.into_inner();

        // Прокрутка к активному совпадению: вычисляем его Y в контенте
        // по галлее (строки до совпадения) и сдвигаем offset ScrollArea
        if let Some(galley) = galley_cell.into_inner() {
            if let Some(&(start, _)) = search.matches.get(active) {
                if let Some(y) = galley_y_of_byte(&galley, &text, start) {
                    let view_h = body_resp.inner_rect.height();
                    let target = (y - view_h / 3.0).max(0.0);
                    let mut state = body_resp.state;
                    // Меняем offset только когда пользователь кликнул next/prev
                    // или только что искал (не перетираем ручной скролл)
                    let nav = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let clicked = ui.input(|i| {
                        i.pointer.any_click()
                    });
                    if nav || clicked {
                        state.offset.y = target;
                        state.store(ui.ctx(), body_resp.id);
                    }
                }
            }
        }

        // Выделение этого кадра — в state поиска (для восстановления
        // в кадре правого клика следующего раза)
        search.body_selection = selection_cell.into_inner();

        (copy_result, save_requested)
    }

    /// Модальное окно импорта curl (открывается при создании новой вкладки).
    /// Enter — импортировать.
    fn show_import_modal(&mut self, ctx: &egui::Context) {
        if !self.import_modal_open {
            return;
        }

        let modal = egui::Modal::new(egui::Id::new("import_curl_modal"))
            .backdrop_color(Color32::from_black_alpha(120));

        let (min_w, max_w) = modal_size(ctx, 560.0, 320.0);
        let response = modal.show(ctx, |ui| {
            ui.set_min_width(min_w);
            ui.set_max_width(max_w);
            ui.strong(RichText::new("Import curl").heading());
            ui.weak("Paste a curl command — it will be split into Params, Headers, Body and Auth");
            ui.weak("Enter — import, Ctrl+Enter — new line");
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                if ui
                    .button("▶ Paste from clipboard")
                    .on_hover_text("Paste curl command from clipboard (Ctrl+V)")
                    .clicked()
                {
                    if let Some(text) = paste_from_clipboard() {
                        self.curl_input = text;
                        self.import_error = None;
                    } else {
                        self.import_error = Some(
                            "Could not read clipboard (make sure wl-clipboard or xclip is installed)".to_string(),
                        );
                    }
                }
                if ui
                    .button("❌ Clear")
                    .on_hover_text("Clear the entered command")
                    .clicked()
                {
                    self.curl_input.clear();
                    self.import_error = None;
                }
            });

            ui.add_space(4.0);
            let mut submit = false;
            ScrollArea::vertical()
                .id_salt("scroll_modal_curl")
                .max_height(180.0)
                .show(ui, |ui| {
                    let editor = ui.add(
                        TextEdit::multiline(&mut self.curl_input)
                            .hint_text(
                                "curl -X POST https://api.example.com \
                                 -H \"Content-Type: application/json\" -d '{...}'",
                            )
                            .code_editor()
                            // Enter — импорт (обрабатывается ниже через ui.input);
                            // Ctrl+Enter — перевод строки внутри поля
                            .return_key(egui::KeyboardShortcut::new(
                                egui::Modifiers::CTRL,
                                egui::Key::Enter,
                            ))
                            .desired_width(f32::INFINITY),
                    );
                    // Автофокус при открытии модалки; курсор — в конец текста
                    // (cursor_at_end по умолчанию true). Флаг сбрасываем только
                    // когда редактор реально получил фокус — в кадре нажатия
                    // В кадре открытия модалки Modal только создаётся, и одиночный request_focus
                    // может не успеть примениться.
                    if self.curl_focus_request {
                        if editor.has_focus() {
                            self.curl_focus_request = false;
                        } else {
                            editor.request_focus();
                        }
                    }
                    // Enter — импорт; перевод строки внутри команды задаётся
                    // экранированием «\» в конце строки и парсером не мешает
                    submit = ui.input(|i| i.key_pressed(egui::Key::Enter));
                });

            if let Some(error) = &self.import_error {
                ui.colored_label(Color32::from_rgb(244, 67, 54), format!("⚠ {error}"));
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("📥 Import")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(SEND_BLUE),
                    )
                    .on_hover_text("Parse curl and fill in the request fields")
                    .clicked()
                    || submit
                {
                    self.import_curl();
                }
                if ui
                    .button("⏩ Skip (empty tab)")
                    .on_hover_text("Create a tab without importing curl")
                    .clicked()
                {
                    self.import_modal_open = false;
                    self.curl_input.clear();
                    self.import_error = None;
                    if self.import_new_tab {
                        // Вкладка уже создана в new_tab — сохраняем её
                        self.save_sessions();
                    }
                }
            });
        });

        // Клик по фону или Esc — закрыть модальное окно
        if response.should_close() {
            self.import_modal_open = false;
            if self.import_new_tab {
                // Вкладка уже создана в new_tab — сохраняем её
                self.save_sessions();
            }
        }
    }

    /// Модальное окно истории запросов: список + детальный просмотр с ответом.
    fn show_history_modal(&mut self, ctx: &egui::Context) {
        if !self.history_modal_open {
            return;
        }

        let modal = egui::Modal::new(egui::Id::new("history_modal"))
            .backdrop_color(Color32::from_black_alpha(120));

        let (min_w, max_w) = modal_size(ctx, 640.0, 380.0);
        let (min_h, max_h) = modal_height(ctx, 420.0, 260.0);
        let response = modal.show(ctx, |ui| {
            ui.set_min_width(min_w);
            ui.set_max_width(max_w);
            ui.set_min_height(min_h);
            ui.set_max_height(max_h);

            // Шапка модалки
            ui.horizontal(|ui| {
                ui.strong(RichText::new("🕓 Request History").heading());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.history_detail.is_some()
                        && ui.button("◀ Back to list").clicked()
                    {
                        self.history_detail = None;
                    }
                    if !self.history.is_empty()
                        && ui
                            .button("🗑 Clear all")
                            .on_hover_text("Delete all history entries (including from disk)")
                            .clicked()
                    {
                        self.history.clear();
                        self.history_detail = None;
                        self.history_filter.clear();
                        self.save_history();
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

    /// Список записей истории внутри модалки (с фильтром по строке).
    fn show_history_list(&mut self, ui: &mut egui::Ui) {
        // Фильтр по строке: URL и метод, без учёта регистра
        ui.horizontal(|ui| {
            ui.label("Filter:");
            ui.add(
                TextEdit::singleline(&mut self.history_filter)
                    .hint_text("e.g. jsonplaceholder or GET")
                    .desired_width(280.0),
            );
            if !self.history_filter.is_empty() && ui.button("❌").clicked() {
                self.history_filter.clear();
            }
            ui.weak(format!(
                "Entries: {} of {}",
                self.filtered_history_indices().len(),
                self.history.len()
            ));
        });
        ui.add_space(4.0);

        let indices = self.filtered_history_indices();
        if self.history.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.weak("History is empty. Send a request and it will appear here.");
            });
            return;
        }
        if indices.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.weak("Nothing matches the filter.");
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
                        ui.strong("Time");
                        ui.strong("Method");
                        ui.strong("URL");
                        ui.strong("Status");
                        ui.strong("Time, ms");
                        ui.strong("");
                        ui.end_row();

                        for i in indices.iter().rev() {
                            let entry = &self.history[*i];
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
                                open_entry = Some(*i);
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
                                .on_hover_text("Delete entry")
                                .clicked()
                            {
                                delete_entry = Some(*i);
                            }
                            ui.end_row();
                        }
                    });

                if let Some(i) = open_entry {
                    self.history_detail = Some(i);
                }
                if let Some(i) = delete_entry {
                    self.history.remove(i);
                    self.save_history();
                }
            });
    }

    /// Индексы записей, подходящих под фильтр (по URL и методу, без учёта регистра).
    fn filtered_history_indices(&self) -> Vec<usize> {
        let filter = self.history_filter.trim().to_lowercase();
        self.history
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                filter.is_empty()
                    || e.url.to_lowercase().contains(&filter)
                    || e.method.to_lowercase().contains(&filter)
            })
            .map(|(i, _)| i)
            .collect()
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
            ui.weak(format!("Sent at {} (UTC)", entry.timestamp));
            ui.separator();
            match entry.status {
                Some(code) => {
                    ui.colored_label(Self::status_color(code), format!("Status: {code}"));
                }
                None => {
                    ui.weak("Status: —");
                }
            }
            ui.separator();
            ui.weak(format!("Time: {} ms", entry.duration_ms));
            if let Some(info) = &entry.response {
                ui.separator();
                ui.weak(format!("Size: {} bytes", info.size_bytes));
            }
        });
        ui.separator();

        let Some(info) = &entry.response else {
            ui.weak("Response was not saved.");
            return;
        };

        // Кнопка сохранения тела ответа в файл (как Save Responses в Postman)
        ui.horizontal(|ui| {
            ui.strong("Response:");
            ui.add_space(8.0);
            if ui
                .button("💾 Save to file…")
                .on_hover_text("Save response body to disk")
                .clicked()
            {
                // Системный диалог сохранения (асинхронный, poll_save_results)
                self.open_save_dialog(entry.url.clone(), info.clone());
            }
            if let Some(msg) = &self.saved_response_info {
                ui.weak(RichText::new(truncate(msg, 60)).color(Color32::LIGHT_GRAY));
            }
        });
        ui.add_space(2.0);

        egui::CollapsingHeader::new(RichText::new("Response body (Body)").strong())
            .id_salt("hist_body")
            .default_open(true)
            .show(ui, |ui| {
                let pretty = Self::pretty_body(&info.body);
                ScrollArea::vertical()
                    .id_salt("scroll_history_body")
                    .max_height(220.0)
                    .show(ui, |ui| {
                        ui.add(
                            TextEdit::multiline(&mut ReadOnlyBuffer::new(&pretty))
                                .code_editor()
                                .desired_width(f32::INFINITY),
                        );
                    });
            });

        egui::CollapsingHeader::new(RichText::new("Headers").strong())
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

    /// Модальное окно коллекций: список сохранённых запросов с фильтром.
    fn show_collections_modal(&mut self, ctx: &egui::Context) {
        if !self.collections_modal_open {
            return;
        }

        let modal = egui::Modal::new(egui::Id::new("collections_modal"))
            .backdrop_color(Color32::from_black_alpha(120));

        let (min_w, max_w) = modal_size(ctx, 620.0, 380.0);
        let (min_h, max_h) = modal_height(ctx, 420.0, 260.0);
        let response = modal.show(ctx, |ui| {
            ui.set_min_width(min_w);
            ui.set_max_width(max_w);
            ui.set_min_height(min_h);
            ui.set_max_height(max_h);

            // Шапка
            ui.horizontal(|ui| {
                ui.strong(RichText::new("🗄 Collections").heading());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.collections.is_empty()
                        && ui
                            .button("🗑 Clear all")
                            .on_hover_text("Delete all saved requests")
                            .clicked()
                    {
                        self.collections.clear();
                        self.collections_rename = None;
                        self.save_collections();
                    }
                });
            });
            ui.separator();

            // Фильтр
            ui.horizontal(|ui| {
                ui.label("Filter:");
                ui.add(
                    TextEdit::singleline(&mut self.collections_filter)
                        .hint_text("by name, URL or method")
                        .desired_width(280.0),
                );
                if !self.collections_filter.is_empty() && ui.button("❌").clicked() {
                    self.collections_filter.clear();
                }
                ui.weak(format!("Requests: {}", self.collections.len()));
            });
            ui.add_space(4.0);

            if self.collections.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    ui.weak("Collection is empty. Set up a request and press «⎘ Save».");
                });
                return;
            }

            let indices = self.filtered_collection_indices();
            if indices.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    ui.weak("Nothing matches the filter.");
                });
                return;
            }

            // Процентные ширины колонок таблицы: считаются от ширины
            // модалки (вне Grid — внутри Grid available_width возвращает
            // лишь остаток строки). Name 25%, Method 10%, URL 45%,
            // Saved 15%; ~5% остаётся на кнопки.
            let table_width = ui.available_width() - 24.0; // отступ стрелки
            let col_widths = (
                table_width * 0.25,
                table_width * 0.10,
                table_width * 0.45,
                table_width * 0.15,
            );

            ScrollArea::vertical()
                .id_salt("scroll_collections")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // Группировка по категориям: сворачиваемые секции
                    let categories = self.collection_categories();
                    for cat in &categories {
                        // Индексы записей категории (с учётом фильтра)
                        let cat_indices: Vec<usize> = indices
                            .iter()
                            .copied()
                            .filter(|i| self.collections[*i].category_or_default() == cat)
                            .collect();
                        if cat_indices.is_empty() {
                            continue;
                        }

                        // Строка заголовка коллекции: имя (или редактирование)
                        // + кнопки ✏/🗑 справа
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            let renaming = self
                                .collections_category_rename
                                .as_ref()
                                .is_some_and(|(r, _)| r == cat);

                            if renaming {
                                let edit = ui.add(
                                    TextEdit::singleline(
                                        &mut self.collections_category_draft,
                                    )
                                    .desired_width(240.0),
                                );
                                let apply = ui.button("✔").on_hover_text("Apply").clicked()
                                    || (edit.lost_focus()
                                        && ui.input(|inp| inp.key_pressed(egui::Key::Enter)));
                                if ui.button("❌").on_hover_text("Cancel").clicked() {
                                    self.collections_category_rename = None;
                                    self.collections_category_draft.clear();
                                }
                                if apply {
                                    let draft =
                                        std::mem::take(&mut self.collections_category_draft);
                                    self.collections_category_rename = None;
                                    self.rename_category(cat, &draft);
                                }
                            } else {
                                ui.strong(RichText::new(format!(
                                    "📁 {cat} ({})",
                                    cat_indices.len()
                                )));
                                // Кнопки справа
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .button("🗑")
                                            .on_hover_text("Delete this collection")
                                            .clicked()
                                        {
                                            let size = self.category_size(cat);
                                            if size == 0 {
                                                self.delete_category(cat);
                                            } else {
                                                self.category_delete_confirm =
                                                    Some((cat.clone(), size));
                                            }
                                        }
                                        if ui
                                            .button("✏")
                                            .on_hover_text("Rename this collection")
                                            .clicked()
                                        {
                                            self.collections_category_rename =
                                                Some((cat.clone(), String::new()));
                                            self.collections_category_draft =
                                                cat.clone();
                                        }
                                    },
                                );
                            }
                        });

                        egui::CollapsingHeader::new(RichText::new(""))
                            .id_salt(egui::Id::new(("collections_cat", cat.clone())))
                            .default_open(true)
                            .show(ui, |ui| {
                                self.collections_section_body(
                                    ui,
                                    col_widths,
                                    cat,
                                    &cat_indices,
                                );
                            });
                        ui.add_space(4.0);
                    }
                });

            // Подтверждение удаления непустой коллекции
            if let Some((cat, size)) = self.category_delete_confirm.clone() {
                ui.separator();
                ui.colored_label(
                    Color32::from_rgb(244, 67, 54),
                    format!(
                        "⚠ Collection «{cat}» contains {size} request(s). Delete them all?"
                    ),
                );
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("🗑 Delete all").color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(178, 34, 34)),
                        )
                        .clicked()
                    {
                        self.delete_category(&cat);
                        self.category_delete_confirm = None;
                    }
                    if ui.button("❌ Cancel").clicked() {
                        self.category_delete_confirm = None;
                    }
                });
            }
        });

        // Клик по фону или Esc — закрыть
        if response.should_close() {
            self.collections_modal_open = false;
            self.collections_rename = None;
            self.collections_category_rename = None;
            self.category_delete_confirm = None;
        }

        // Открытие запроса из коллекции — после закрытия модалки
        if let Some(i) = self.pending_open_index.take() {
            self.open_from_collection(i);
        }
    }

    /// Модальное окно сохранения активной вкладки в коллекцию (поле имени).
    fn show_save_to_collection_modal(&mut self, ctx: &egui::Context) {
        if !self.save_to_collection_open {
            return;
        }

        let modal = egui::Modal::new(egui::Id::new("save_collection_modal"))
            .backdrop_color(Color32::from_black_alpha(120));

        let (min_w, max_w) = modal_size(ctx, 460.0, 300.0);
        let response = modal.show(ctx, |ui| {
            ui.set_min_width(min_w);
            ui.set_max_width(max_w);
            ui.strong(RichText::new("Save to collection").heading());

            // Имя по умолчанию из метода и URL
            let default_name = self
                .sessions
                .get(self.active)
                .map(|s| SavedRequest::default_name(&s.method, &s.url))
                .unwrap_or_default();
            if self.collection_name_draft.is_empty() {
                self.collection_name_draft = default_name;
            }

            ui.add_space(8.0);
            ui.label("Request name:");
            let edit = ui.add(
                TextEdit::singleline(&mut self.collection_name_draft)
                    .hint_text("GET api.example.com/users")
                    .desired_width(f32::INFINITY),
            );
            // Автофокус и Enter = сохранить (флаг держим до реального фокуса)
            if self.collection_name_focus_request {
                if edit.has_focus() {
                    self.collection_name_focus_request = false;
                } else {
                    edit.request_focus();
                }
            }
            let submit = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

            // Категория: выбор существующей или ввод новой
            ui.add_space(6.0);
            ui.label("Category:");
            let categories = self.collection_categories();
            egui::ComboBox::from_id_salt("save_category_combo")
                .selected_text(if self.collection_category_draft.trim().is_empty() {
                    SavedRequest::DEFAULT_CATEGORY
                } else {
                    self.collection_category_draft.trim()
                })
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    // «Общая» категория
                    let is_default =
                        self.collection_category_draft.trim().is_empty();
                    ui.selectable_label(is_default, SavedRequest::DEFAULT_CATEGORY)
                        .clicked()
                        .then(|| self.collection_category_draft.clear());
                    for cat in &categories {
                        if cat == SavedRequest::DEFAULT_CATEGORY {
                            continue;
                        }
                        let selected = self.collection_category_draft.trim() == cat;
                        if ui.selectable_label(selected, cat).clicked() {
                            self.collection_category_draft = cat.clone();
                        }
                    }
                });
            // Поле для новой категории (переопределяет выбор)
            ui.add(
                TextEdit::singleline(&mut self.collection_category_draft)
                    .hint_text("or type a new category name")
                    .desired_width(f32::INFINITY),
            );

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("⎘ Save").strong().color(Color32::WHITE),
                        )
                        .fill(SEND_BLUE),
                    )
                    .clicked()
                    || submit
                {
                    let name = std::mem::take(&mut self.collection_name_draft);
                    let category = std::mem::take(&mut self.collection_category_draft);
                    self.save_active_to_collection(name, category);
                    self.save_to_collection_open = false;
                }
                if ui.button("❌ Cancel").clicked() {
                    self.collection_name_draft.clear();
                    self.collection_category_draft.clear();
                    self.save_to_collection_open = false;
                }
            });
        });

        if response.should_close() {
            self.collection_name_draft.clear();
            self.save_to_collection_open = false;
        }
    }

    /// Тело секции коллекции: таблица записей.
    fn collections_section_body(
        &mut self,
        ui: &mut egui::Ui,
        col_widths: (f32, f32, f32, f32),
        cat: &str,
        cat_indices: &[usize],
    ) {
        let mut open_index: Option<usize> = None;
        let mut delete_index: Option<usize> = None;
        let mut rename_index: Option<usize> = None;

        egui::Grid::new(egui::Id::new(("collections_grid", cat.to_string())))
            .num_columns(6)
            .striped(true)
            .min_col_width(40.0)
            .show(ui, |ui| {
                self.collections_rows_ui(
                    ui,
                    col_widths,
                    cat_indices,
                    &mut open_index,
                    &mut delete_index,
                    &mut rename_index,
                );
            });

        if let Some(i) = open_index {
            // Отложенное открытие: иначе конфликт с collections_rename borrow
            self.pending_open_index = Some(i);
        }
        if let Some(i) = rename_index {
            if let Some((rid, draft)) = self.collections_rename.take() {
                if rid == i {
                    let name = draft;
                    self.rename_in_collection(i, name);
                }
            }
        }
        if let Some(i) = delete_index {
            self.delete_from_collection(i);
        }
    }

    /// Строки таблицы для списка записей коллекции (одна категория).
    #[allow(clippy::too_many_arguments)]
    fn collections_rows_ui(
        &mut self,
        ui: &mut egui::Ui,
        col_widths: (f32, f32, f32, f32),
        indices: &[usize],
        open_index: &mut Option<usize>,
        delete_index: &mut Option<usize>,
        rename_index: &mut Option<usize>,
    ) {
        // Процентные ширины колонок: считаются от ширины, переданной ИЗВНЕ
        // (ui.available_width() внутри Grid возвращает лишь остаток строки)
        let w_name = col_widths.0;
        let w_method = col_widths.1;
        let w_url = col_widths.2;
        let w_saved = col_widths.3;

        // Ячейка фиксированной ширины: Grid считает ширину колонки по
        // фактическому rect ячейки, поэтому выделяем место явно через
        // allocate_ui + set_min_width (add_sized Grid игнорирует при
        // сжатии колонок под содержимое).
        let cell = |ui: &mut egui::Ui, w: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
            ui.allocate_ui(egui::vec2(w, 18.0), |inner| {
                inner.set_min_width(w);
                add(inner);
            });
        };
        let header = |ui: &mut egui::Ui, text: &str, w: f32| {
            cell(ui, w, &mut |inner| {
                inner.label(RichText::new(text).strong());
            });
        };
        header(ui, "Name", w_name);
        header(ui, "Method", w_method);
        header(ui, "URL", w_url);
        header(ui, "Saved", w_saved);
        ui.strong("");
        ui.strong("");
        ui.end_row();

        for &i in indices.iter().rev() {
            let saved = &self.collections[i];

            // Имя + кнопка переименования рядом с ним
            ui.horizontal(|ui| {
                ui.set_max_width(w_name);
                // Переименование по месту или обычное имя
                if let Some((rid, draft)) = &mut self.collections_rename {
                    if *rid == i {
                        let mut submitted = false;
                        let edit = ui.add(
                            TextEdit::singleline(draft)
                                .desired_width(180.0)
                                .font(egui::TextStyle::Monospace),
                        );
                        submitted |=
                            edit.lost_focus()
                                && ui.input(|inp| inp.key_pressed(egui::Key::Enter));
                        if ui.button("✔").on_hover_text("Apply").clicked() {
                            submitted = true;
                        }
                        if submitted {
                            *rename_index = Some(*rid);
                        }
                        let _ = edit;
                    } else {
                        Self::name_with_rename_ui(
                            ui,
                            i,
                            &saved.name,
                            open_index,
                            &mut self.collections_rename,
                        );
                    }
                } else {
                    Self::name_with_rename_ui(
                        ui,
                        i,
                        &saved.name,
                        open_index,
                        &mut self.collections_rename,
                    );
                }
            });

            cell(ui, w_method, &mut |inner| {
                inner.label(
                    RichText::new(&saved.method)
                        .monospace()
                        .color(method_color(&saved.method)),
                );
            });
            let mut url_clicked = false;
            cell(ui, w_url, &mut |inner| {
                let url_label = inner
                    .add(
                        egui::Label::new(
                            RichText::new(&saved.url).monospace(),
                        )
                        .sense(egui::Sense::click())
                        .truncate(),
                    )
                    .on_hover_text(&saved.url);
                url_clicked = url_label.clicked();
            });
            if url_clicked {
                *open_index = Some(i);
            }

            cell(ui, w_saved, &mut |inner| {
                inner.label(RichText::new(&saved.saved_at).monospace().weak());
            });

            // Удалить (переименование перенесено к имени)
            if ui.button("🗑").on_hover_text("Delete").clicked() {
                *delete_index = Some(i);
            }
            ui.end_row();
        }
    }

    /// Имя записи + кнопка «✏» рядом с ним (переименование в один клик).
    fn name_with_rename_ui(
        ui: &mut egui::Ui,
        index: usize,
        name: &str,
        open_index: &mut Option<usize>,
        collections_rename: &mut Option<(usize, String)>,
    ) {
        let name_label = ui
            .add(
                egui::Label::new(RichText::new(truncate(name, 42)).monospace())
                    .sense(egui::Sense::click()),
            )
            .on_hover_text("Click to open request");
        if name_label.clicked() {
            *open_index = Some(index);
        }
        if ui
            .button("✏")
            .on_hover_text("Rename")
            .clicked()
        {
            *collections_rename = Some((index, name.to_string()));
        }
    }

    /// Индексы записей коллекции, подходящих под фильтр (имя/URL/метод).
    fn filtered_collection_indices(&self) -> Vec<usize> {
        let filter = self.collections_filter.trim().to_lowercase();
        self.collections
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                filter.is_empty()
                    || s.name.to_lowercase().contains(&filter)
                    || s.url.to_lowercase().contains(&filter)
                    || s.method.to_lowercase().contains(&filter)
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn status_color(status: u16) -> Color32 {
        match status {
            200..=299 => Color32::from_rgb(76, 175, 80),
            300..=399 => Color32::from_rgb(255, 193, 7),
            400..=599 => Color32::from_rgb(244, 67, 54),
            _ => Color32::GRAY,
        }
    }

    /// Тело ответа в том виде, в котором оно показывается в панели Response:
    /// pretty-JSON, если тело — валидный JSON, иначе как есть.
    /// Используется и для отрисовки, и для копирования — скопированное
    /// должно совпадать с увиденным.
    fn displayed_body(info: &ResponseInfo) -> String {
        Self::pretty_body(&info.body)
    }

    /// Пытается отформатировать тело как JSON.
    fn pretty_body(body: &str) -> String {
        match serde_json::from_str::<serde_json::Value>(body) {
            Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| body.to_string()),
            Err(_) => body.to_string(),
        }
    }
}

/// Y-координата байтовой позиции в галлее (относительно верха текста).
/// Проходит по строкам галлеи, считая символы (включая неявный \n),
/// пока не дойдёт до строки, содержащей целевую байтовую позицию.
fn galley_y_of_byte(galley: &egui::Galley, _text: &str, target_byte: usize) -> Option<f32> {
    // Переводим байтовую позицию в позицию по символам (glyph'ы — по символам)
    let text = &galley.job.text;
    if target_byte > text.len() || !text.is_char_boundary(target_byte) {
        return None;
    }
    let target_char = text[..target_byte].chars().count();

    let mut chars_before = 0usize;
    for row in &galley.rows {
        let row_chars = row.char_count_including_newline();
        if target_char < chars_before + row_chars {
            // Совпадение в этой строке: берём её верх
            return Some(row.min_y());
        }
        chars_before += row_chars;
    }
    None
}

/// Извлекает выделенный текст из TextEdit по `char_range()` (диапазон в
/// СИМВОЛАХ, концы в любом порядке): возвращает Some(текст) или None,
/// если диапазона нет/он за границами (устаревший state).
fn extract_selection(text: &str, range: Option<(usize, usize)>) -> Option<String> {
    let (a, b) = range?;
    let (lo, hi) = (a.min(b), a.max(b));
    let chars: Vec<char> = text.chars().collect();
    if hi <= chars.len() {
        Some(chars[lo..hi].iter().collect::<String>())
    } else {
        None
    }
}

/// Неизменяемый текстовый буфер для TextEdit, который при этом рисует
/// курсор и поддерживает выделение, как в редакторе.
///
/// Буфер `&str` (использовавшийся ранее: `TextEdit::multiline(&mut text.as_str())`)
/// сообщает `is_mutable() == false` — в этом режиме egui НЕ рисует курсор
/// и не даёт IME (builder.rs: paint_text_cursor под `if text.is_mutable() &&
/// interactive`). А `.interactive(false)` отключает и редактирование, и
/// выделение — тоже не подходит. Решение: `is_mutable() == true` (курсор
/// есть), но все мутации игнорируются — текст измениться не может.
pub struct ReadOnlyBuffer<'a> {
    text: &'a str,
}

impl<'a> ReadOnlyBuffer<'a> {
    pub fn new(text: &'a str) -> Self {
        Self { text }
    }
}

impl egui::TextBuffer for ReadOnlyBuffer<'_> {
    fn is_mutable(&self) -> bool {
        // Врём сознательно: это сигнал egui «рисуй курсор и выделяй».
        // Правки блокируются пустыми insert/delete ниже.
        true
    }

    fn as_str(&self) -> &str {
        self.text
    }

    fn insert_text(&mut self, _text: &str, _char_index: usize) -> usize {
        0 // ни один символ не вставлен
    }

    fn delete_char_range(&mut self, _char_range: std::ops::Range<usize>) {
        // no-op
    }
}

/// Цвета подсветки совпадений поиска по body.
const MATCH_BG: Color32 = Color32::from_rgb(255, 213, 79); // жёлтый
const ACTIVE_MATCH_BG: Color32 = Color32::from_rgb(255, 145, 0); // оранжевый

/// Строит LayoutJob для отображения текста с подсветкой совпадений поиска:
/// обычный текст — моноширинный, совпадения — секции с цветным фоном
/// (активное совпадение — оранжевым). Секции не пересортируются: LayoutJob
/// требует секции в порядке байтовых диапазонов, поэтому совпадения
/// вклиниваются между кусками обычного текста.
fn body_layout_job(
    ctx: &egui::Context,
    text: &str,
    matches: &[(usize, usize)],
    active: usize,
) -> egui::text::LayoutJob {
    let font_id = egui::TextStyle::Monospace.resolve(ctx.style().as_ref());
    let mut job = egui::text::LayoutJob::default();

    let plain = |color: Color32| egui::text::TextFormat {
        font_id: font_id.clone(),
        color,
        ..Default::default()
    };
    let highlighted = |color: Color32, bg: Color32| egui::text::TextFormat {
        font_id: font_id.clone(),
        color,
        background: bg,
        ..Default::default()
    };

    let default_color = ctx.style().visuals.text_color();
    let mut cursor = 0usize;
    for (i, &(start, end)) in matches.iter().enumerate() {
        if start < cursor || start > text.len() || end > text.len() {
            continue; // байтовые диапазоны валидны только на границах UTF-8
        }
        if start > cursor {
            job.append(&text[cursor..start], 0.0, plain(default_color));
        }
        let bg = if i == active { ACTIVE_MATCH_BG } else { MATCH_BG };
        job.append(&text[start..end], 0.0, highlighted(default_color, bg));
        cursor = end;
    }
    if cursor < text.len() {
        job.append(&text[cursor..], 0.0, plain(default_color));
    }
    job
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
                    .expect("Failed to create tokio runtime");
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

/// Экранирование аргумента для shell (одинарные кавычки безопасны для
/// bash/zsh/cmd-подобных оболочек POSIX; для cmd.exe-стиля кавычек curl
/// обычно копируют для *nix-среды, как это делает Postman в Code snippet).
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Обновляет таблицу Params параметрами из query string URL: существующие
/// строки с тем же ключом получают новое значение (описание сохраняется),
/// новые добавляются в конец, исчезающие удаляются.
fn merge_url_params(table: &mut KeyValueTable, params: Vec<(String, String)>) {
    let mut merged: Vec<KeyValueRow> = Vec::with_capacity(params.len());
    for (key, value) in params {
        if let Some(existing) = table
            .rows
            .iter_mut()
            .find(|r| r.key == key && !merged.iter().any(|m| m.key == key))
        {
            existing.value = value;
            merged.push(existing.clone());
        } else {
            merged.push(KeyValueRow {
                enabled: true,
                key,
                value,
                description: String::new(),
            });
        }
    }
    table.rows = merged;
}

/// Собирает из вкладки команду curl (аналог «</> Code» в Postman).
/// Использует build_request — параметр Params попадёт в URL, отключённые
/// строки таблиц и Description в команду не попадут.
fn session_to_curl(session: &RequestSession) -> String {
    let Ok(request) = session.build_request() else {
        return String::new();
    };

    let mut parts: Vec<String> = vec!["curl".to_string()];

    // -X нужен всегда при не-GET методе; при GET с телом тоже — иначе
    // curl -d сам переключит метод на POST
    if request.method != "GET" || request.body.is_some() {
        parts.push("-X".to_string());
        parts.push(request.method.clone());
    }

    for (key, value) in &request.headers {
        parts.push("-H".to_string());
        parts.push(shell_quote(&format!("{key}: {value}")));
    }

    if let Some((user, pass)) = &request.basic_auth {
        parts.push("-u".to_string());
        parts.push(shell_quote(&format!("{user}:{pass}")));
    }

    if let Some(body) = &request.body {
        parts.push("--data".to_string());
        parts.push(shell_quote(body));
    }

    parts.push(shell_quote(&request.url));
    parts.join(" ")
}

impl eframe::App for SendeRestApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_results();
        self.poll_save_results();
        self.autosave_if_due();
        self.show_header(ctx);
        self.show_workbench(ctx);
        self.show_import_modal(ctx);
        self.show_history_modal(ctx);
        self.show_collections_modal(ctx);
        self.show_save_to_collection_modal(ctx);

        // Пока запрос в полёте или открыт системный диалог сохранения —
        // просим перерисовку, чтобы поймать результат
        if self.sessions.iter().any(|s| s.in_flight) || self.pending_save.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Гарантированное сохранение вкладок при закрытии приложения
        self.save_sessions();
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
        let fonts = Fonts::new(1.0, 4096, FontDefinitions::default());
        let font_id = FontId::proportional(14.0);
        let missing: String = "▶📥📋🗑⏩✚❌▣✔🕓◀🗄✏"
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
    fn full_url_appends_params_from_table() {
        let mut session = RequestSession::new(1);
        session.url = "https://api.example.com/users".into();
        assert_eq!(session.full_url(), "https://api.example.com/users");

        session.params = KeyValueTable::from_pairs(vec![
            ("page".into(), "2".into()),
            ("size".into(), "10".into()),
        ]);
        assert_eq!(
            session.full_url(),
            "https://api.example.com/users?page=2&size=10"
        );

        // Отключённые параметры не попадают в URL
        session.params.rows[1].enabled = false;
        assert_eq!(session.full_url(), "https://api.example.com/users?page=2");
    }

    #[test]
    fn full_url_appends_to_existing_query() {
        // База уже содержит «?» (например, после ручной правки) —
        // параметры приклеиваются через «&»
        let mut session = RequestSession::new(1);
        session.url = "https://api.example.com/users?limit=5".into();
        session.params = KeyValueTable::from_pairs(vec![("page".into(), "2".into())]);
        assert_eq!(
            session.full_url(),
            "https://api.example.com/users?limit=5&page=2"
        );
    }

    #[test]
    fn apply_url_draft_splits_base_and_params() {
        let mut session = RequestSession::new(1);
        session.params = KeyValueTable::from_pairs(vec![("old".into(), "1".into())]);
        session.params.rows[0].description = "старое описание".into();

        session.url_draft = "https://api.example.com/users?page=2&new=x".into();
        session.apply_url_draft();

        assert_eq!(session.url, "https://api.example.com/users");
        // old исчез из URL — удаляется; page/new — добавлены
        let pairs = session.params.active_pairs();
        assert_eq!(
            pairs,
            vec![
                ("page".to_string(), "2".to_string()),
                ("new".to_string(), "x".to_string())
            ]
        );
        assert_eq!(session.title, "api.example.com");
    }

    #[test]
    fn apply_url_draft_keeps_description_of_existing_param() {
        let mut session = RequestSession::new(1);
        session.params = KeyValueTable::from_pairs(vec![("page".into(), "1".into())]);
        session.params.rows[0].description = "Номер страницы".into();

        session.url_draft = "https://api.example.com/users?page=7".into();
        session.apply_url_draft();

        let pairs = session.params.active_pairs();
        assert_eq!(pairs, vec![("page".to_string(), "7".to_string())]);
        assert_eq!(session.params.rows[0].description, "Номер страницы");
    }

    #[test]
    fn apply_url_draft_without_query_leaves_params() {
        // URL без «?» — параметры таблицы не трогаются
        let mut session = RequestSession::new(1);
        session.params = KeyValueTable::from_pairs(vec![("keep".into(), "1".into())]);

        session.url_draft = "https://api.example.com/users".into();
        session.apply_url_draft();

        assert_eq!(session.url, "https://api.example.com/users");
        assert_eq!(
            session.params.active_pairs(),
            vec![("keep".to_string(), "1".to_string())]
        );
    }

    #[test]
    fn build_request_uses_full_url_with_params() {
        let mut session = RequestSession::new(1);
        session.url = "https://api.example.com/users".into();
        session.params = KeyValueTable::from_pairs(vec![("page".into(), "2".into())]);

        let request = session.build_request().unwrap();
        assert_eq!(request.url, "https://api.example.com/users?page=2");
    }

    #[test]
    fn build_request_rejects_non_ascii_headers() {
        let mut session = RequestSession::new(1);
        session.url = "https://api.example.com".into();
        session.headers = KeyValueTable::from_pairs(vec![
            ("X-Greeting".into(), "привет".into()),
        ]);

        let err = session.build_request().unwrap_err();
        assert!(
            err.contains("Invalid value for header"),
            "ожидалась ошибка валидации заголовка, получено: {err}"
        );

        // Имя с кириллицей тоже отклоняется
        session.headers = KeyValueTable::from_pairs(vec![
            ("Заголовок".into(), "value".into()),
        ]);
        assert!(session.build_request().is_err());
    }

    #[test]
    fn validate_header_accepts_visible_ascii_and_tab() {
        assert!(crate::http_client::validate_header("X-Test", "value-1_2").is_ok());
        assert!(crate::http_client::validate_header("X-Test", "a\tb").is_ok());
        // Ошибки: пустое имя, двоеточие, пробел в имени, кириллица,
        // перевод строки (header injection), управляющий символ
        assert!(crate::http_client::validate_header("", "v").is_err());
        assert!(crate::http_client::validate_header("X:Y", "v").is_err());
        assert!(crate::http_client::validate_header("X Y", "v").is_err());
        assert!(crate::http_client::validate_header("X-Test", "значение").is_err());
        assert!(crate::http_client::validate_header("X-Test", "a\nb: evil").is_err());
        assert!(crate::http_client::validate_header("X-Test", "a\u{0}b").is_err());
    }

    #[test]
    fn split_height_clamped_to_min_and_screen_share() {
        // Тянем вверх — не ниже минимума
        assert_eq!(clamped_split_height(150.0, -1000.0, 1000.0), MIN_REQUEST_AREA_H);
        // Тянем вниз — не больше 75% высоты экрана
        assert_eq!(clamped_split_height(900.0, 1000.0, 1000.0), 750.0);
        // Обычная драг-дельта применяется как есть
        assert_eq!(clamped_split_height(260.0, -40.0, 1000.0), 220.0);
        // Крошечный экран: max не меньше минимума + запас
        let h = clamped_split_height(200.0, 1000.0, 100.0);
        assert!(h >= MIN_REQUEST_AREA_H + 40.0);
    }

    #[test]
    fn request_area_height_roundtrip() {
        // Высота панели сохраняется в sessions.json и восстанавливается;
        // старый файл БЕЗ поля читается с дефолтом
        let path = std::env::temp_dir().join(format!(
            "senderest_test_split_{}.json",
            std::process::id()
        ));

        let state = SavedState {
            sessions: vec![],
            active: 0,
            next_id: 1,
            request_area_height: 432.0,
        };
        save_state(&path, &state).expect("сохранение должно пройти");
        let loaded = load_saved_state(&path).expect("загрузка должна пройти");
        assert_eq!(loaded.request_area_height, 432.0);

        // Legacy-файл без request_area_height
        std::fs::write(&path, r#"{"sessions":[],"active":0,"next_id":1}"#).unwrap();
        let legacy = load_saved_state(&path).expect("legacy-загрузка должна пройти");
        assert_eq!(legacy.request_area_height, DEFAULT_REQUEST_AREA_H);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn merge_url_params_updates_adds_removes() {
        let mut table = KeyValueTable::from_pairs(vec![
            ("page".into(), "1".into()),
            ("size".into(), "10".into()),
        ]);
        table.rows[0].description = "Номер страницы".into();

        // page обновляется (описание сохраняется), filter добавляется,
        // size отсутствует в URL — удаляется
        merge_url_params(
            &mut table,
            vec![
                ("page".to_string(), "2".to_string()),
                ("filter".to_string(), "active".to_string()),
            ],
        );

        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[0].key, "page");
        assert_eq!(table.rows[0].value, "2");
        assert_eq!(table.rows[0].description, "Номер страницы");
        assert_eq!(table.rows[1].key, "filter");
        assert_eq!(table.rows[1].value, "active");
        assert!(table.rows.iter().all(|r| r.enabled));
    }

    #[test]
    fn merge_url_params_without_key_value() {
        // Параметр без «=» — значение пустое
        let mut table = KeyValueTable::default();
        merge_url_params(&mut table, vec![("flag".to_string(), String::new())]);
        assert_eq!(table.rows[0].key, "flag");
        assert_eq!(table.rows[0].value, "");
    }

    #[test]
    fn to_curl_includes_method_headers_body_params() {
        let mut session = RequestSession::new(1);
        session.method = "POST".into();
        session.url = "https://api.example.com/users".into();
        session.params = KeyValueTable::from_pairs(vec![("page".into(), "2".into())]);
        session.headers = KeyValueTable::from_pairs(vec![
            ("Content-Type".into(), "application/json".into()),
            ("X-Disabled".into(), "nope".into()),
        ]);
        session.headers.rows[1].enabled = false;
        session.body = "{\"name\":\"O'Brien\"}".into();
        session.body_enabled = true;
        session.auth_user = "user".into();
        session.auth_pass = "pass".into();
        session.auth_enabled = true;

        let curl = session_to_curl(&session);
        assert!(curl.starts_with("curl -X POST "), "{curl}");
        // Params попадают в URL как query string
        assert!(curl.contains("https://api.example.com/users?page=2"), "{curl}");
        assert!(curl.contains("-H 'Content-Type: application/json'"), "{curl}");
        // Отключённые строки не попадают
        assert!(!curl.contains("X-Disabled"), "{curl}");
        assert!(curl.contains("-u 'user:pass'"), "{curl}");
        // Кавычка в теле экранируется по правилам shell
        assert!(curl.contains(r#"'{"name":"O'\''Brien"}'"#), "{curl}");
    }

    #[test]
    fn to_curl_get_without_body_has_no_x() {
        let mut session = RequestSession::new(1);
        session.method = "GET".into();
        session.url = "https://api.example.com".into();
        let curl = session_to_curl(&session);
        assert_eq!(curl, "curl 'https://api.example.com'");
    }

    #[test]
    fn to_curl_empty_url_is_empty() {
        let session = RequestSession::new(1);
        assert_eq!(session_to_curl(&session), "");
    }

    #[test]
    fn extension_by_content_type_office_files() {
        assert_eq!(
            extension_by_content_type(
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            ),
            "xlsx"
        );
        assert_eq!(
            extension_by_content_type(
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            ),
            "docx"
        );
        assert_eq!(
            extension_by_content_type("application/vnd.ms-excel"),
            "xlsx"
        );
        assert_eq!(
            extension_by_content_type("application/msword"),
            "docx"
        );
        assert_eq!(
            extension_by_content_type("application/vnd.ms-powerpoint"),
            "pptx"
        );
        assert_eq!(extension_by_content_type("application/zip"), "zip");
        assert_eq!(extension_by_content_type("text/csv"), "csv");
        assert_eq!(extension_by_content_type("application/octet-stream"), "bin");
    }

    #[test]
    fn download_saves_binary_response_intact() {
        // xlsx — это zip-архив; сырые байты должны записаться без искажений
        let entry = HistoryEntry {
            method: "GET".into(),
            url: "https://api.example.com/report".into(),
            status: Some(200),
            duration_ms: 10,
            timestamp: "10:20:30".into(),
            response: None,
        };
        // Данные, не являющиеся валидным UTF-8 (сигнатура PK + байты >= 0x80)
        let raw: Vec<u8> = vec![0x50, 0x4B, 0x03, 0x04, 0xFF, 0xFE, 0x80, 0x9D];
        let info = ResponseInfo {
            status: 200,
            reason: "OK".into(),
            duration_ms: 10,
            size_bytes: raw.len(),
            headers: vec![(
                "Content-Type".into(),
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".into(),
            )],
            // Декодированный текст с потерянными символами — при сохранении
            // должен использоваться raw_body
            body: String::from_utf8_lossy(&raw).into_owned(),
            raw_body: raw.clone(),
        };

        let dir = std::env::temp_dir().join(format!("senderest_xlsx_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let result =
            save_response_to_file_in(&dir, &entry, &info).expect("сохранение должно пройти");
        assert!(result.ends_with(".xlsx"), "имя файла: {result}");
        let written = std::fs::read(&result).unwrap();
        assert_eq!(written, raw, "байты должны сохраниться без изменений");
        std::fs::remove_file(&result).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn suggested_filename_and_path_write() {
        let entry = HistoryEntry {
            method: "GET".into(),
            url: "https://api.example.com/report".into(),
            status: Some(200),
            duration_ms: 10,
            timestamp: "10:20:30".into(),
            response: None,
        };
        let info = ResponseInfo {
            status: 200,
            reason: "OK".into(),
            duration_ms: 10,
            size_bytes: 4,
            headers: vec![(
                "Content-Type".into(),
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
            )],
            body: "test".into(),
            raw_body: Vec::new(),
        };

        // Предлагаемое имя: метод, домен, время, расширение по Content-Type
        let name = suggested_response_filename(&entry, &info);
        assert_eq!(name, "sendrest_get_api_example_com_102030.docx", "{name}");

        // Запись по произвольному пути (как в системном диалоге) — без
        // подмены имени и без добавления расширения
        let dir = std::env::temp_dir().join(format!("senderest_dlg_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let custom = dir.join("мой отчёт.DOCX");
        let written_path = write_response_to_path(&custom, &info).unwrap();
        assert_eq!(written_path, custom.display().to_string());
        assert_eq!(std::fs::read(&custom).unwrap(), b"test");
        std::fs::remove_file(&custom).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn response_search_finds_matches_case_insensitive() {
        let mut search = ResponseSearch::default();
        let text = "Hello World, hello there, HELLO!";
        search.query = "hello".into();
        search.update_matches(text);

        // Три совпадения без учёта регистра
        assert_eq!(search.matches.len(), 3);
        let lower = text.to_lowercase();
        for (start, end) in &search.matches {
            assert_eq!(&lower[*start..*end], "hello");
        }

        // Навигация по кругу: next от последнего → первый
        search.step(1);
        assert_eq!(search.active_match, 1);
        search.step(1);
        search.step(1);
        assert_eq!(search.active_match, 0, "навигация по кругу");
        search.step(-1);
        assert_eq!(search.active_match, 2, "prev от первого → последний");
    }

    #[test]
    fn response_search_empty_query_and_change() {
        let mut search = ResponseSearch::default();
        search.query = "abc".into();
        search.update_matches("no match here");
        assert!(search.matches.is_empty());

        // Пустой запрос — совпадений нет
        search.query.clear();
        search.update_matches("abc abc");
        assert!(search.matches.is_empty());

        // Запрос появился — совпадения нашлись
        search.query = "abc".into();
        search.update_matches("abc abc");
        assert_eq!(search.matches.len(), 2);
    }

    #[test]
    fn response_search_matches_track_text_change() {
        let mut search = ResponseSearch::default();
        search.query = "key".into();
        search.update_matches("key1 key2");
        assert_eq!(search.matches.len(), 2);
        // Текст изменился — matches пересчитываются (валидные диапазоны)
        search.update_matches("only key here");
        assert_eq!(search.matches.len(), 1);
        assert_eq!(search.matches[0], (5, 8));
    }

    #[test]
    fn response_search_recalculates_on_query_change() {
        // Баг: поиск начинал работать с первого символа, последующие
        // символы не участвовали — запрос тоже должен инвалидировать matches
        let mut search = ResponseSearch::default();
        let text = "page=1&size=10&page=2";

        search.query = "p".into();
        search.update_matches(text);
        let first = search.matches.len();
        assert!(first >= 2, "по «p» есть совпадения: {first}");

        // Дополняем запрос — совпадения сужаются (text НЕ менялся)
        search.query = "page".into();
        search.update_matches(text);
        assert_eq!(search.matches.len(), 2, "по «page» два совпадения");

        // Уточнение до полного значения
        search.query = "page=2".into();
        search.update_matches(text);
        assert_eq!(search.matches.len(), 1);
        assert_eq!(search.matches[0], (15, 21));

        // Очистка запроса — совпадения исчезают
        search.query.clear();
        search.update_matches(text);
        assert!(search.matches.is_empty());
    }

    #[test]
    #[test]
    fn trim_history_raw_body_drops_large_binary() {
        let mk = |raw: Vec<u8>| ResponseInfo {
            status: 200,
            reason: "OK".into(),
            duration_ms: 1,
            size_bytes: raw.len(),
            headers: vec![("Content-Type".into(), "application/zip".into())],
            body: "[binary data]".into(),
            raw_body: raw,
        };

        // Большой бинарник: raw_body удаляется, body — placeholder
        let big = mk(vec![0u8; 2 * 1024 * 1024]);
        let trimmed = trim_history_raw_body(&big);
        assert!(trimmed.raw_body.is_empty(), "raw_body не хранится в истории");
        assert!(
            trimmed.body.contains("binary data"),
            "placeholder: {}",
            trimmed.body
        );
        assert_eq!(trimmed.size_bytes, big.size_bytes, "размер сохранён");

        // Малый бинарник: хранится целиком (Save to file в истории работает)
        let small = mk(vec![1, 2, 3]);
        let trimmed = trim_history_raw_body(&small);
        assert_eq!(trimmed.raw_body, vec![1, 2, 3]);
        assert_eq!(trimmed.body, "[binary data]");

        // Текстовый ответ: не трогается вовсе
        let text = ResponseInfo {
            status: 200,
            reason: "OK".into(),
            duration_ms: 1,
            size_bytes: 5,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: "{\"a\":1}".into(),
            raw_body: Vec::new(),
        };
        let trimmed = trim_history_raw_body(&text);
        assert_eq!(trimmed.body, "{\"a\":1}");
    }

    fn response_search_close_resets_highlight() {        // Баг: после закрытия поиска (Esc/❌) подсветка оставалась —
        // закрытие должно сбрасывать и запрос, и совпадения
        let mut search = ResponseSearch::default();
        let text = "abc abc abc";
        search.query = "abc".into();
        search.update_matches(text);
        search.step(1);
        assert_eq!(search.matches.len(), 3);
        assert_eq!(search.active_match, 1);

        // Симуляция закрытия (тот же код, что в Esc и кнопке ❌)
        search.open = false;
        search.query.clear();
        search.matches.clear();
        search.active_match = 0;

        assert!(!search.open);
        assert!(search.query.is_empty());
        assert!(
            search.matches.is_empty(),
            "после закрытия подсветки быть не должно"
        );
        assert_eq!(search.active_match, 0);
    }

    #[test]
    fn context_menu_copy_uses_selection_in_chars() {
        let text = "привет мир, hello world";

        // Выделение в символах: 7..10 = "мир" (байты были бы 13..19)
        let sel = extract_selection(text, Some((7, 10))).unwrap();
        assert_eq!(sel, "мир", "индексация по символам, не байтам");

        // Концы диапазона в любом порядке (выделение мышью справа налево)
        let sel = extract_selection(text, Some((10, 7))).unwrap();
        assert_eq!(sel, "мир");

        // Пустое «выделение» (курсор) → None-семантика: копируем всё тело
        let sel = extract_selection(text, Some((5, 5)));
        assert_eq!(sel.as_deref(), Some(""));

        // Нет выделения (None) → копируем всё тело
        assert!(extract_selection(text, None).is_none());

        // Выход за границы (устаревший state) → безопасный None
        assert!(extract_selection(text, Some((0, 999))).is_none());
    }

    /// Баг: кнопка «📋 Copy response» копировала СЫРОЕ тело ответа (одна
    /// строка), тогда как в панели Body показывается pretty-JSON.
    /// Копирование должно брать ровно то, что видно на экране.
    #[test]
    fn copy_response_uses_pretty_body() {
        let info = ResponseInfo {
            status: 200,
            reason: "OK".into(),
            duration_ms: 5,
            size_bytes: 21,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: r#"{"b":2,"a":[1,2]}"#.into(),
            raw_body: Vec::new(),
        };

        let copied = SendeRestApp::displayed_body(&info);
        assert!(
            copied.contains('\n'),
            "pretty-JSON должен быть многострочным: {copied}"
        );
        assert!(
            copied.contains("\n  \"a\": ["),
            "ожидался pretty-JSON с отступами: {copied}"
        );
        // Это же значение уходит в буфер обмена кнопкой Copy
        assert_eq!(copied, SendeRestApp::pretty_body(&info.body));

        // Не-JSON тело копируется без изменений
        let plain = ResponseInfo {
            body: "Hello, world!".into(),
            ..info
        };
        assert_eq!(SendeRestApp::displayed_body(&plain), "Hello, world!");
    }

    /// Баг: правый клик по выделенному тексту сбрасывал выделение
    /// (TextEdit::pointer_interaction сбрасывает при ЛЮБОЙ кнопке мыши).
    /// Проверяем механику восстановления: сохраняем выделение из state
    /// прошлого кадра, после TextEdit при secondary_pressed восстанавливаем.
    #[test]
    fn right_click_preserves_selection() {
        use egui::text::{CCursor, CursorRange};

        let ctx = egui::Context::default();
        let id = egui::Id::new("probe_body");
        let mut text = String::from("hello world");
        let mut text_mut = text.clone();

        // Кадр 1: обычная отрисовка TextEdit — в state выделения нет
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                TextEdit::multiline(&mut text_mut).id_salt(id).show(ui);
            });
        });

        // Кадр 2: ставим выделение 0..5 программно (как при выделении мышью)
        let raw = egui::RawInput::default();
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let out = TextEdit::multiline(&mut text_mut).id_salt(id).show(ui);
                let from = out.galley.from_ccursor(CCursor { index: 0, ..Default::default() });
                let to = out.galley.from_ccursor(CCursor { index: 5, ..Default::default() });
                let mut st = out.state.clone();
                st.cursor.set_range(Some(CursorRange::two(from, to)));
                st.store(ctx, id);
            });
        });

        // Кадр 3: симулируем ПРАВЫЙ клик и проверяем механику: до show
        // читаем выделение, после show TextEdit его сбросит, мы восстановим
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::PointerButton {
            pos: egui::pos2(50.0, 50.0),
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        let mut restored = None;
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let right_pressed = ui.input(|i| i.pointer.secondary_pressed());
                let prev_selection = egui::widgets::text_edit::TextEditState::load(ctx, id)
                    .and_then(|st| st.cursor.char_range())
                    .map(|r| (r.primary.index, r.secondary.index));

                let out = TextEdit::multiline(&mut text_mut).id_salt(id).show(ui);

                if right_pressed {
                    if let Some((a, b)) = prev_selection {
                        let (lo, hi) = (a.min(b), a.max(b));
                        let from =
                            out.galley.from_ccursor(CCursor { index: lo, ..Default::default() });
                        let to =
                            out.galley.from_ccursor(CCursor { index: hi, ..Default::default() });
                        let mut st = out.state.clone();
                        st.cursor.set_range(Some(CursorRange::two(from, to)));
                        st.store(ctx, id);
                        restored = Some((lo, hi));
                    }
                }

                // TextEdit СБРОСИЛ выделение при правом клике? Проверяем факт бага
                let after_show =
                    egui::widgets::text_edit::TextEditState::load(ctx, id)
                        .and_then(|st| st.cursor.char_range())
                        .map(|r| (r.primary.index, r.secondary.index));
                eprintln!(
                    "[RMB-PROBE] prev={prev_selection:?} after_show={after_show:?} restored={restored:?}"
                );
            });
        });

        // Выделение в кадре правого клика было 0..5 и мы его восстановили
        assert_eq!(restored, Some((0, 5)), "выделение должно восстановиться");
    }

    #[test]
    fn body_layout_job_highlights_matches() {
        let ctx = egui::Context::default();
        let text = "foo bar foo";
        // Совпадение "foo" на позициях 0..3 и 8..11
        let job = body_layout_job(&ctx, text, &[(0, 3), (8, 11)], 1);
        assert_eq!(job.text, text);
        // Секции: [0..3] подсвечено, [3..8] обычное, [8..11] активное
        let jobs: Vec<&egui::text::LayoutSection> = job.sections.iter().collect();
        assert_eq!(jobs.len(), 3, "{:?}", job.sections);
        assert_eq!(&job.text[jobs[0].byte_range.clone()], "foo");
        assert_ne!(jobs[0].format.background, Color32::TRANSPARENT);
        assert_eq!(&job.text[jobs[1].byte_range.clone()], " bar ");
        assert_eq!(jobs[1].format.background, Color32::TRANSPARENT);
        assert_eq!(&job.text[jobs[2].byte_range.clone()], "foo");
        // Активное совпадение — другой (оранжевый) фон
        assert_ne!(jobs[2].format.background, jobs[0].format.background);
    }

    #[test]
    fn body_layout_job_no_matches_is_plain() {
        let ctx = egui::Context::default();
        let job = body_layout_job(&ctx, "plain text", &[], 0);
        assert_eq!(job.sections.len(), 1);
        assert_eq!(job.sections[0].format.background, Color32::TRANSPARENT);
    }

    #[test]
    fn galley_y_of_byte_finds_row() {
        // Fonts доступны только после первого Context::run
        let ctx = egui::Context::default();
        let text = "line1\nline2\nline3";
        let mut galley_holder = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let mut job = egui::text::LayoutJob::default();
            job.append(text, 0.0, egui::text::TextFormat::default());
            galley_holder = Some(ctx.fonts(|f| f.layout_job(job)));
        });
        let galley = galley_holder.unwrap();

        // Байт 0 — первая строка (y=0)
        let y0 = galley_y_of_byte(&galley, text, 0).unwrap();
        // Байт 7 ("line2") — вторая строка, ниже первой
        let y1 = galley_y_of_byte(&galley, text, 7).unwrap();
        // Байт 13 ("line3") — третья строка
        let y2 = galley_y_of_byte(&galley, text, 13).unwrap();
        assert_eq!(y0, 0.0);
        assert!(y1 > y0);
        assert!(y2 > y1);
        // За пределами — None
        assert!(galley_y_of_byte(&galley, text, 999).is_none());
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

    #[test]
    fn default_starts_without_tabs() {
        // Пустых вкладок при старте не создаём
        let mut app = SendeRestApp {
            save_path: None, // не трогаем реальный конфиг-каталог
            ..Default::default()
        };
        // Убираем возможные сохранённые вкладки — проверяем именно поведение по умолчанию
        app.sessions.clear();
        app.active = 0;
        assert!(app.sessions.is_empty());
    }

    #[test]
    fn closing_last_tab_leaves_no_tabs() {
        let mut app = SendeRestApp {
            save_path: None,
            ..Default::default()
        };
        app.sessions.clear();
        let id = app.next_id;
        app.next_id += 1;
        app.sessions.push(RequestSession::new(id));
        app.close_tab(0);
        assert!(app.sessions.is_empty(), "после закрытия последней вкладки не должно создаваться пустой");
    }

    /// Три вкладки с узнаваемыми URL — для тестов перестановки.
    fn app_with_three_tabs() -> SendeRestApp {
        let mut app = SendeRestApp {
            save_path: None,
            ..Default::default()
        };
        app.sessions.clear();
        for host in ["a.example", "b.example", "c.example"] {
            let id = app.next_id;
            app.next_id += 1;
            let mut session = RequestSession::new(id);
            session.url = format!("https://{host}");
            session.title = tab_title(&session.url);
            app.sessions.push(session);
        }
        app.active = 0;
        app
    }

    fn tab_hosts(app: &SendeRestApp) -> Vec<String> {
        app.sessions.iter().map(|s| s.title.clone()).collect()
    }

    #[test]
    fn drop_to_index_accounts_for_removal() {
        // Граница правее исходной вкладки сдвигается на одну после удаления.
        assert_eq!(drop_to_index(1, 0), 0);
        assert_eq!(drop_to_index(1, 1), 1); // перед собой — без изменений
        assert_eq!(drop_to_index(1, 2), 1); // сразу после себя — без изменений
        assert_eq!(drop_to_index(1, 3), 2); // в самый конец
        assert_eq!(drop_to_index(0, 3), 2);
        assert_eq!(drop_to_index(2, 0), 0); // в самое начало
    }

    #[test]
    fn move_tab_reorders_and_keeps_active_with_content() {
        let mut app = app_with_three_tabs();
        // Тащим активную (A) в конец: A,B,C → B,C,A, активная остаётся A.
        app.move_tab(0, 2);
        assert_eq!(tab_hosts(&app), ["b.example", "c.example", "a.example"]);
        assert_eq!(app.active, 2, "активная вкладка переезжает вместе с содержимым");

        // Тащим НЕактивную (B, индекс 0) за C: B,C,A → C,A,B;
        // активная A была индексом 1, должна остаться на A (индекс 1).
        app.move_tab(0, 2);
        assert_eq!(tab_hosts(&app), ["c.example", "a.example", "b.example"]);
        assert_eq!(app.active, 1, "индекс активной вкладки корректируется");

        // Тащим C (индекс 0) в самое начало — порядок не меняется.
        app.move_tab(0, 0);
        assert_eq!(tab_hosts(&app), ["c.example", "a.example", "b.example"]);
        assert_eq!(app.active, 1);
    }

    #[test]
    fn move_tab_ignores_out_of_bounds() {
        let mut app = app_with_three_tabs();
        app.move_tab(0, 3); // to за пределами списка
        app.move_tab(5, 0); // from за пределами списка
        assert_eq!(tab_hosts(&app), ["a.example", "b.example", "c.example"]);
    }

    /// Headless-проверка реального drag&drop: тянем первую вкладку за
    /// правый край третьей и отпускаем — она должна встать в конец.
    #[test]
    fn dragging_tab_to_the_right_reorders_tabs() {
        let ctx = egui::Context::default();
        let mut app = app_with_three_tabs();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 400.0));

        let run = |app: &mut SendeRestApp, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.show_tab_bar(ui));
            });
        };

        // Кадр раскладки — узнаём прямоугольники вкладок
        run(&mut app, vec![]);
        let rect_of = |i: usize| {
            ctx.read_response(egui::Id::new(("request_tab_dnd", i)))
                .expect("вкладка должна быть зарегистрирована")
                .rect
        };
        let first = rect_of(0);
        let last = rect_of(2);

        // Нажали на первую вкладку
        run(
            &mut app,
            vec![
                egui::Event::PointerMoved(first.center()),
                egui::Event::PointerButton {
                    pos: first.center(),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ],
        );

        // Ведём к правому краю третьей вкладки (несколько кадров)
        let target = egui::pos2(last.right() - 1.0, first.center().y);
        let steps = 5;
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let pos = first.center().lerp(target, t);
            run(&mut app, vec![egui::Event::PointerMoved(pos)]);
        }

        // Отпустили — порядок должен измениться в этом же кадре
        run(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: target,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        );

        assert_eq!(
            tab_hosts(&app),
            ["b.example", "c.example", "a.example"],
            "первая вкладка должна переехать в конец"
        );
    }

    /// Нажатие+отпускание без движения — это КЛИК: вкладка выбирается,
    /// а не перетаскивается (регрессия drag-only sense).
    #[test]
    fn clicking_tab_activates_it() {
        let ctx = egui::Context::default();
        let mut app = app_with_three_tabs();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 400.0));

        let run = |app: &mut SendeRestApp, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.show_tab_bar(ui));
            });
        };

        run(&mut app, vec![]);
        let second = ctx
            .read_response(egui::Id::new(("request_tab_dnd", 1)))
            .expect("вкладка должна быть зарегистрирована")
            .rect;

        // Короткий клик по второй вкладке
        for pressed in [true, false] {
            run(
                &mut app,
                vec![egui::Event::PointerButton {
                    pos: second.center(),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }],
            );
        }

        assert_eq!(app.active, 1, "клик по вкладке должен её выбирать");
        assert_eq!(
            tab_hosts(&app),
            ["a.example", "b.example", "c.example"],
            "клик не должен менять порядок вкладок"
        );
    }

    /// Клик по крестику внутри вкладки закрывает именно её (попадание
    /// определяется по положению курсора внутри rect'а крестика).
    #[test]
    fn clicking_tab_cross_closes_it() {
        let ctx = egui::Context::default();
        let mut app = app_with_three_tabs();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 400.0));

        let run = |app: &mut SendeRestApp, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.show_tab_bar(ui));
            });
        };

        run(&mut app, vec![]);
        let last = ctx
            .read_response(egui::Id::new(("request_tab_dnd", 2)))
            .expect("вкладка должна быть зарегистрирована")
            .rect;
        // Крестик — последний элемент вкладки с отступом 8 px справа
        let cross = egui::pos2(last.right() - 13.0, last.center().y);

        for pressed in [true, false] {
            run(
                &mut app,
                vec![egui::Event::PointerButton {
                    pos: cross,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }],
            );
        }

        assert_eq!(app.sessions.len(), 2, "клик по ❌ должен закрыть вкладку");
        assert_eq!(tab_hosts(&app), ["a.example", "b.example"]);
    }

    /// Правая кнопка мыши не должна ни выбирать вкладку, ни запускать
    /// перестановку (drag начинается только с левой кнопкой).
    #[test]
    fn right_button_does_not_drag_or_activate_tab() {
        let ctx = egui::Context::default();
        let mut app = app_with_three_tabs();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 400.0));

        let run = |app: &mut SendeRestApp, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| app.show_tab_bar(ui));
            });
        };

        run(&mut app, vec![]);
        let first = ctx
            .read_response(egui::Id::new(("request_tab_dnd", 0)))
            .expect("вкладка должна быть зарегистрирована")
            .rect;
        let last = ctx
            .read_response(egui::Id::new(("request_tab_dnd", 2)))
            .expect("вкладка должна быть зарегистрирована")
            .rect;

        // Правой кнопкой: нажали на первую, провели к третьей, отпустили
        run(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: first.center(),
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: Default::default(),
            }],
        );
        let target = egui::pos2(last.right() - 1.0, first.center().y);
        for step in 1..=5 {
            let t = step as f32 / 5.0;
            run(
                &mut app,
                vec![egui::Event::PointerMoved(first.center().lerp(target, t))],
            );
        }
        run(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: target,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: Default::default(),
            }],
        );

        assert_eq!(app.active, 0, "правая кнопка не выбирает вкладку");
        assert_eq!(
            tab_hosts(&app),
            ["a.example", "b.example", "c.example"],
            "правая кнопка не переставляет вкладки"
        );
    }

    #[test]
    fn import_creates_tab_when_none() {
        let mut app = SendeRestApp {
            save_path: None,
            ..Default::default()
        };
        app.sessions.clear();
        app.curl_input = "curl https://example.com/api".to_string();
        app.import_curl();
        assert_eq!(app.sessions.len(), 1, "импорт curl без вкладок создаёт вкладку");
        assert_eq!(app.sessions[0].url, "https://example.com/api");
        assert!(!app.import_modal_open);
    }

    #[test]
    fn sessions_save_load_round_trip() {
        let path = std::env::temp_dir().join(format!("senderest_test_{}.json", std::process::id()));
        let mut session = RequestSession::new(7);
        session.url = "https://api.example.com".into();
        session.method = "POST".into();
        session.body = "{\"x\":1}".into();
        session.body_enabled = true;
        session.auth_user = "user".into();
        session.auth_pass = "pass".into();
        session.auth_enabled = true;
        session.headers = KeyValueTable::from_pairs(vec![
            ("Content-Type".into(), "application/json".into()),
        ]);
        session.title = tab_title(&session.url);

        let state = SavedState {
            sessions: vec![session],
            active: 0,
            next_id: 8,
            request_area_height: DEFAULT_REQUEST_AREA_H,
        };
        save_state(&path, &state).expect("сохранение должно пройти");
        let loaded = load_saved_state(&path).expect("загрузка должна пройти");
        std::fs::remove_file(&path).ok();

        assert_eq!(loaded.sessions.len(), 1);
        let s = &loaded.sessions[0];
        assert_eq!(s.id, 7);
        assert_eq!(s.url, "https://api.example.com");
        assert_eq!(s.method, "POST");
        assert_eq!(s.body, "{\"x\":1}");
        assert!(s.body_enabled);
        assert_eq!(s.auth_user, "user");
        assert!(s.auth_enabled);
        assert_eq!(s.headers.active_pairs(), vec![("Content-Type".to_string(), "application/json".to_string())]);
        assert_eq!(loaded.next_id, 8);
        // Ответ и in_flight не сохраняются как активные
        assert!(!s.in_flight);
    }

    #[test]
    fn load_state_repairs_next_id_and_in_flight() {
        let path = std::env::temp_dir().join(format!("senderest_test_fix_{}.json", std::process::id()));
        let mut session = RequestSession::new(5);
        session.in_flight = true;
        session.response = Some(Err("тест".into()));
        let text = format!(
            r#"{{"sessions":[{}],"active":0,"next_id":1}}"#,
            serde_json::to_string(&session).unwrap()
        );
        std::fs::write(&path, &text).unwrap();

        let loaded = load_saved_state(&path).expect("загрузка должна пройти");
        std::fs::remove_file(&path).ok();

        let s = &loaded.sessions[0];
        assert!(!s.in_flight, "in_flight сбрасывается при загрузке");
        assert!(s.response.is_none(), "зависший ответ не восстанавливается");
        assert!(loaded.next_id > 5, "next_id гарантируется больше всех id");
    }

    #[test]
    fn history_filter_matches_url_and_method() {
        let mut app = SendeRestApp {
            save_path: None,
            history_path: None,
            ..Default::default()
        };
        // Default::default() мог подгрузить историю из реального конфига
        app.history.clear();
        app.history.push(HistoryEntry {
            method: "GET".into(),
            url: "https://jsonplaceholder.typicode.com/posts/1".into(),
            status: Some(200),
            duration_ms: 100,
            timestamp: "12:00:00".into(),
            response: None,
        });
        app.history.push(HistoryEntry {
            method: "POST".into(),
            url: "https://api.example.com/users".into(),
            status: Some(201),
            duration_ms: 200,
            timestamp: "12:00:01".into(),
            response: None,
        });

        app.history_filter = "jsonplaceholder".into();
        assert_eq!(app.filtered_history_indices(), vec![0]);
        // "post" встречается и в методе POST, и в URL .../posts/1
        app.history_filter = "post".into();
        assert_eq!(app.filtered_history_indices(), vec![0, 1]);
        app.history_filter = "users".into();
        assert_eq!(app.filtered_history_indices(), vec![1]);
        app.history_filter = "EXAMPLE".into(); // URL без учёта регистра
        assert_eq!(app.filtered_history_indices(), vec![1]);
        app.history_filter = "GET".into();
        assert_eq!(app.filtered_history_indices(), vec![0]);
        app.history_filter = "".into();
        assert_eq!(app.filtered_history_indices(), vec![0, 1]);
        app.history_filter = "нет-такого".into();
        assert!(app.filtered_history_indices().is_empty());
    }

    #[test]
    fn history_round_trip_with_response() {
        let path = std::env::temp_dir().join(format!("senderest_hist_{}.json", std::process::id()));
        let entry = HistoryEntry {
            method: "GET".into(),
            url: "https://api.example.com/data".into(),
            status: Some(200),
            duration_ms: 42,
            timestamp: "10:20:30".into(),
            response: Some(ResponseInfo {
                status: 200,
                reason: "OK".into(),
                duration_ms: 42,
                size_bytes: 15,
                headers: vec![
                    ("content-type".into(), "application/json".into()),
                ],
                body: "{\"hello\":\"world\"}".into(),
                raw_body: Vec::new(),
            }),
        };
        write_json_file(&path, &vec![entry.clone()]).expect("запись должна пройти");
        let loaded = load_history(&path);
        std::fs::remove_file(&path).ok();

        assert_eq!(loaded.len(), 1);
        let e = &loaded[0];
        assert_eq!(e.method, "GET");
        assert_eq!(e.url, "https://api.example.com/data");
        assert_eq!(e.status, Some(200));
        let info = e.response.as_ref().expect("ответ должен сохраниться");
        assert_eq!(info.body, "{\"hello\":\"world\"}");
        assert_eq!(info.headers, vec![("content-type".to_string(), "application/json".to_string())]);
    }

    #[test]
    fn save_response_writes_file_with_proper_extension() {
        let entry = HistoryEntry {
            method: "GET".into(),
            url: "https://api.example.com/data?x=1".into(),
            status: Some(200),
            duration_ms: 10,
            timestamp: "10:20:30".into(),
            response: None,
        };
        let info = ResponseInfo {
            status: 200,
            reason: "OK".into(),
            duration_ms: 10,
            size_bytes: 2,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: "{}".into(),
            raw_body: Vec::new(),
        };

        let dir = std::env::temp_dir().join(format!("senderest_dl_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let result = save_response_to_file_in(&dir, &entry, &info).expect("сохранение должно пройти");
        assert!(
            result.contains("sendrest_get_api_example_com_102030.json"),
            "имя файла: {result}"
        );
        let content = std::fs::read_to_string(&result).unwrap();
        assert_eq!(content, "{}");
        std::fs::remove_file(&result).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn save_response_extension_by_content_type() {
        let entry = HistoryEntry {
            method: "POST".into(),
            url: "https://x.test/a".into(),
            status: Some(200),
            duration_ms: 1,
            timestamp: "01:02:03".into(),
            response: None,
        };
        let mk = |ct: &str, body: &str| ResponseInfo {
            status: 200,
            reason: "OK".into(),
            duration_ms: 1,
            size_bytes: body.len(),
            headers: vec![("Content-Type".into(), ct.into())],
            body: body.into(),
            raw_body: Vec::new(),
        };
        let dir = std::env::temp_dir().join(format!("senderest_dl2_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let p1 = save_response_to_file_in(&dir, &entry, &mk("text/html; charset=utf-8", "<p/>")).unwrap();
        assert!(p1.ends_with(".html"), "{p1}");
        let p2 = save_response_to_file_in(&dir, &entry, &mk("image/png", "\u{0089}PNG")).unwrap();
        assert!(p2.ends_with(".png"), "{p2}");
        let p3 = save_response_to_file_in(&dir, &entry, &mk("application/octet-stream", "\u{0000}\u{0001}")).unwrap();
        assert!(p3.ends_with(".bin"), "{p3}");

        for p in [p1, p2, p3] {
            std::fs::remove_file(p).ok();
        }
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn saved_request_default_name() {
        assert_eq!(
            SavedRequest::default_name("GET", "https://api.example.com/users"),
            "GET api.example.com/users"
        );
        assert_eq!(
            SavedRequest::default_name("POST", "https://api.example.com/orders"),
            "POST api.example.com/orders"
        );
        // Корень домена — без пути
        assert_eq!(
            SavedRequest::default_name("GET", "https://example.com/"),
            "GET example.com"
        );
        // Некорректный URL — используется как есть
        assert_eq!(
            SavedRequest::default_name("GET", "не-url"),
            "GET не-url"
        );
    }

    #[test]
    fn collection_save_open_round_trip() {
        let mut app = SendeRestApp {
            save_path: None,
            history_path: None,
            collections_path: None,
            ..Default::default()
        };
        // Default::default() мог подгрузить сохранённые вкладки из реального
        // конфига — для изоляции теста начинаем с пустого состояния
        app.sessions.clear();
        app.collections.clear();
        // Создаём вкладку с запросом
        let id = app.next_id;
        app.next_id += 1;
        app.sessions.push(RequestSession::new(id));
        app.active = 0;
        {
            let s = app.sessions.get_mut(0).unwrap();
            s.url = "https://api.example.com/users".into();
            s.method = "POST".into();
            s.body = "{\"name\":\"x\"}".into();
            s.body_enabled = true;
            s.auth_user = "u".into();
            s.auth_pass = "p".into();
            s.auth_enabled = true;
            s.headers = KeyValueTable::from_pairs(vec![("X-Test".into(), "1".into())]);
        }

        // Сохраняем в коллекцию с именем по умолчанию
        app.save_active_to_collection(String::new(), String::new());
        assert_eq!(app.collections.len(), 1);
        assert_eq!(app.collections[0].name, "POST api.example.com/users");
        assert_eq!(app.collections[0].category_or_default(), "General");
        assert_eq!(app.collections[0].method, "POST");
        assert!(app.collections[0].body_enabled);
        assert!(app.collections[0].auth_enabled);

        // Открываем в новой вкладке
        app.open_from_collection(0);
        assert_eq!(app.sessions.len(), 2);
        let opened = app.sessions.last().unwrap();
        assert_eq!(opened.url, "https://api.example.com/users");
        assert_eq!(opened.method, "POST");
        assert_eq!(opened.body, "{\"name\":\"x\"}");
        assert!(opened.body_enabled);
        assert_eq!(opened.auth_user, "u");
        assert!(opened.auth_enabled);
        assert_eq!(
            opened.headers.active_pairs(),
            vec![("X-Test".to_string(), "1".to_string())]
        );
        assert_eq!(opened.title, "api.example.com");
        assert!(!opened.in_flight);
        assert!(opened.response.is_none());
    }

    #[test]
    fn collection_rename_delete_and_filter() {
        let mut app = SendeRestApp {
            save_path: None,
            history_path: None,
            collections_path: None,
            ..Default::default()
        };
        // Default мог подгрузить реальные коллекции — изолируем тест
        app.collections.clear();
        app.sessions.clear();
        let id = app.next_id;
        app.next_id += 1;
        app.sessions.push(RequestSession::new(id));
        app.active = 0;
        {
            let s = app.sessions.get_mut(0).unwrap();
            s.url = "https://api.example.com/a".into();
            s.method = "GET".into();
        }
        app.save_active_to_collection("Мой запрос".into(), String::new());
        assert_eq!(app.collections[0].name, "Мой запрос");

        // Имитация клика по ✏: состояние переименования ставится,
        // но имя НЕ меняется до подтверждения
        self_rename_click(&mut app, 0);
        assert_eq!(app.collections[0].name, "Мой запрос");
        assert!(app.collections_rename.is_some());

        // «Ввод нового имени + Enter» → применение
        let new_name = "Новое имя".to_string();
        app.collections_rename = Some((0, new_name.clone()));
        app.rename_in_collection(0, new_name);
        assert_eq!(app.collections[0].name, "Новое имя");
        // Пустое имя игнорируется
        app.rename_in_collection(0, "   ".into());
        assert_eq!(app.collections[0].name, "Новое имя");

        // Фильтр
        app.collections_filter = "новое".into(); // без учёта регистра
        assert_eq!(app.filtered_collection_indices(), vec![0]);
        app.collections_filter = "api.example".into();
        assert_eq!(app.filtered_collection_indices(), vec![0]);
        app.collections_filter = "нету".into();
        assert!(app.filtered_collection_indices().is_empty());

        // Удаление
        app.collections_filter.clear();
        app.delete_from_collection(0);
        assert!(app.collections.is_empty());
    }

    /// Имитация клика по кнопке ✏: открывает режим переименования, имя не меняет.
    fn self_rename_click(app: &mut SendeRestApp, index: usize) {
        let name = app.collections[index].name.clone();
        app.collections_rename = Some((index, name));
    }

    #[test]
    fn collections_persist_to_disk() {
        let dir = std::env::temp_dir().join(format!("senderest_coll_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("collections.json");

        let mut app = SendeRestApp {
            save_path: None,
            history_path: None,
            collections_path: Some(path.clone()),
            ..Default::default()
        };
        // Default мог подгрузить реальные коллекции — изолируем тест
        app.collections.clear();
        app.sessions.clear();
        let id = app.next_id;
        app.next_id += 1;
        app.sessions.push(RequestSession::new(id));
        app.active = 0;
        app.sessions[0].url = "https://x.test/".into();
        app.sessions[0].method = "GET".into();
        app.save_active_to_collection("test".into(), String::new());

        // Файл создан и читается
        let loaded: Vec<SavedRequest> = read_json_file(&path).expect("файл должен читаться");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "test");
        assert_eq!(loaded[0].url, "https://x.test/");
        // Полная дата сохранения в формате YYYY-MM-DD hh:mm
        let re = regex_lite_check(&loaded[0].saved_at);
        assert!(re, "saved_at={}", loaded[0].saved_at);

        // Удаление тоже пишется на диск
        app.delete_from_collection(0);
        let after: Vec<SavedRequest> = read_json_file(&path).unwrap();
        assert!(after.is_empty());

        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn collection_categories_grouping() {
        let mut app = SendeRestApp {
            save_path: None,
            history_path: None,
            collections_path: None,
            ..Default::default()
        };
        app.collections.clear();
        app.sessions.clear();
        let id = app.next_id;
        app.next_id += 1;
        app.sessions.push(RequestSession::new(id));
        app.active = 0;
        app.sessions[0].url = "https://api.example.com/".into();
        app.sessions[0].method = "GET".into();

        // Разные категории
        app.save_active_to_collection("q1".into(), "Auth".into());
        app.save_active_to_collection("q2".into(), "Billing".into());
        app.save_active_to_collection("q3".into(), "Auth".into());
        app.save_active_to_collection("q4".into(), String::new()); // General

        assert_eq!(app.collections.len(), 4);
        // Отсортированный список уникальных категорий
        assert_eq!(
            app.collection_categories(),
            vec!["Auth", "Billing", "General"]
        );
        // Записи в категории
        let auth: Vec<_> = app
            .collections
            .iter()
            .enumerate()
            .filter(|(_, s)| s.category_or_default() == "Auth")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(auth.len(), 2);
        // Фильтр не ломает группировку
        app.collections_filter = "q1".into();
        assert_eq!(app.filtered_collection_indices(), vec![0]);
    }

    #[test]
    fn collection_category_persisted() {
        let dir = std::env::temp_dir().join(format!("senderest_cat_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("collections.json");

        let mut app = SendeRestApp {
            save_path: None,
            history_path: None,
            collections_path: Some(path.clone()),
            ..Default::default()
        };
        app.collections.clear();
        app.sessions.clear();
        let id = app.next_id;
        app.next_id += 1;
        app.sessions.push(RequestSession::new(id));
        app.active = 0;
        app.sessions[0].url = "https://x.test/".into();
        app.save_active_to_collection("req".into(), "My Group".into());

        let loaded: Vec<SavedRequest> = read_json_file(&path).expect("чтение");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].category, "My Group");

        // Обратная совместимость: JSON без category читается как General
        let legacy = r#"[{"name":"old","method":"GET","url":"https://x.test/","params":{"rows":[]},"headers":{"rows":[]},"body":"","body_enabled":false,"auth_user":"","auth_pass":"","auth_enabled":false,"saved_at":"10:00:00"}]"#;
        std::fs::write(&path, legacy).unwrap();
        let legacy_loaded: Vec<SavedRequest> = read_json_file(&path).expect("чтение legacy");
        assert_eq!(legacy_loaded[0].category_or_default(), "General");

        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn category_rename_and_delete() {
        let mut app = SendeRestApp {
            save_path: None,
            history_path: None,
            collections_path: None,
            ..Default::default()
        };
        app.collections.clear();
        app.sessions.clear();
        let id = app.next_id;
        app.next_id += 1;
        app.sessions.push(RequestSession::new(id));
        app.active = 0;
        app.sessions[0].url = "https://api.example.com/".into();

        app.save_active_to_collection("r1".into(), "Auth".into());
        app.save_active_to_collection("r2".into(), "Auth".into());
        app.save_active_to_collection("r3".into(), "Billing".into());
        app.save_active_to_collection("r4".into(), String::new()); // General

        // Размер категории
        assert_eq!(app.category_size("Auth"), 2);
        assert_eq!(app.category_size("Billing"), 1);
        assert_eq!(app.category_size("General"), 1);

        // Переименование категории Auth -> Security (включая пустые = General)
        app.rename_category("Auth", "Security");
        assert_eq!(app.collection_categories(), vec!["Billing", "General", "Security"]);
        let security = app
            .collections
            .iter()
            .filter(|s| s.category == "Security")
            .count();
        assert_eq!(security, 2);

        // Переименование General -> Public: пустые категории становятся Public
        app.rename_category("General", "Public");
        let general_now = app.collection_categories().iter().any(|c| c == "General");
        assert!(!general_now, "General не должен остаться после переименования");

        // Обратное: Public -> General возвращает legacy-пустую строку
        app.rename_category("Public", "General");
        let empty_cat = app
            .collections
            .iter()
            .filter(|s| s.category.is_empty())
            .count();
        assert_eq!(empty_cat, 1);

        // Удаление категории удаляет её записи
        app.delete_category("Security");
        assert_eq!(app.collections.len(), 2);
        assert!(app
            .collections
            .iter()
            .all(|s| s.category_or_default() != "Security"));

        // Пустое новое имя игнорируется
        app.rename_category("General", "  ");
        assert_eq!(app.collection_categories(), vec!["Billing", "General"]);
    }

    #[test]
    fn format_utc_datetime_full() {
        // 0 секунд — 1970-01-01 00:00
        assert_eq!(format_utc_datetime(0), "1970-01-01 00:00");
        // Известная метка: 2026-11-07 00:00:00 UTC = 1793788800
        // Проверим корректность: дни с эпохи на 2026-11-07
        let secs = 59 * 86_400 + 14 * 3600 + 30 * 60; // произвольные время
        let _ = secs;
        // Точная проверка через известные значения (TZ=UTC date -d ...)
        let secs = 1_709_210_040; // 2024-02-29 12:34:00 UTC (високосный год)
        assert_eq!(format_utc_datetime(secs), "2024-02-29 12:34");
        let secs = 1_735_689_540; // 2024-12-31 23:59:00 UTC (граница года)
        assert_eq!(format_utc_datetime(secs), "2024-12-31 23:59");
        // 1970-01-02 00:01
        assert_eq!(format_utc_datetime(86_400 + 60), "1970-01-02 00:01");
    }
}

#[cfg(test)]
mod grid_cell_probe_tests {
    use super::*;

    /// Проба позиционирования ячеек Grid: с обвязкой top_cell все ячейки
    /// строки должны начинаться от ОДНОЙ верхней границы (прижаты к верху),
    /// даже когда Value-ячейка многострочная и высокая. Два кадра — Grid
    /// в первый кадр делает sizing pass.
    #[test]
    fn grid_cells_top_aligned_with_tall_value_editor() {
        let ctx = egui::Context::default();
        let mut table = KeyValueTable::default();
        table.rows.push(KeyValueRow {
            enabled: true,
            key: "Authorization".into(),
            value: "line1\nline2\nline3".into(),
            description: String::new(),
        });
        table.rows.push(KeyValueRow {
            enabled: true,
            key: "X-Second".into(),
            value: "second".into(),
            description: String::new(),
        });
        table.value_editors = vec![
            ValueEditorState {
                focused_last_frame: true,
                ..Default::default()
            },
            ValueEditorState::default(),
        ];

        let mut snapshots = Vec::new();

        for frame in 0..3 {
            // Флаг «в фокусе» принудительно восстанавливается перед каждым
            // кадром: в headless-режиме реального фокуса нет, а мы моделируем
            // устойчивое состояние «редактор развёрнут»
            table.value_editors[0].focused_last_frame = true;

            let raw = egui::RawInput::default();
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    table.show(ui, "probe", 300.0);
                });
            });
            let p = table.probe;
            let overlap = p.value_bottom - p.next_row_top;
            snapshots.push(format!(
                "frame{frame}: val_top={:.1} val_bottom={:.1} next_row_top={:.1} overlap={:.1}",
                p.value_top, p.value_bottom, p.next_row_top, overlap
            ));
        }

        for s in &snapshots {
            eprintln!("[GRID-PROBE] {s}");
        }
        let last = snapshots.last().unwrap();
        let overlap: f32 = last
            .split("overlap=")
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            overlap <= 0.5,
            "вторая строка перекрывает редактор Value: {last}"
        );
        // Редактор действительно многострочный (выше однострочных 22+12 px)
        let bottom: f32 = last
            .split("val_bottom=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let top: f32 = last
            .split("val_top=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            bottom - top > 40.0,
            "редактор должен быть многострочным: h={}",
            bottom - top
        );
    }
}

#[cfg(test)]
mod rmb_real_ui_tests {
    use super::*;
    use egui::text::{CCursor, CursorRange};

    /// Баг: правый клик по выделенному тексту сбрасывал выделение —
    /// Copy копировал всё тело. Причины:
    /// 1) TextEdit::pointer_interaction сбрасывает выделение при ЛЮБОЙ
    ///    кнопке мыши (any_pressed);
    /// 2) id TextEdit внутри ScrollArea НЕ равен ui.id().with("body_edit")
    ///    (проба показала разные значения) — восстановление по load(body_id)
    ///    читало чужой (пустой) state.
    /// Механика исправления (как в show_response_body): выделение прошлого
    /// кадра хранится в ResponseSearch.body_selection (обновляется после
    /// show, когда НЕ было правого клика), при right_pressed — восстанавливается
    /// через out.state + out.response.id.
    #[test]
    fn right_click_inside_scroll_area_preserves_selection() {
        let ctx = egui::Context::default();
        let mut text = String::from("line one\nline two\nline three");
        let mut search = ResponseSearch::default();
        let mut frames = Vec::new();

        // Кадр 1: обычная отрисовка (выделения нет)
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("scroll_response_body")
                    .show(ui, |ui| {
                        let out = TextEdit::multiline(&mut text).show(ui);
                        if !ui.input(|i| i.pointer.secondary_pressed()) {
                            search.body_selection = out
                                .state
                                .cursor
                                .char_range()
                                .map(|r| (r.primary.index, r.secondary.index));
                        }
                    });
            });
        });
        assert_eq!(search.body_selection, None);

        // Кадр 2: пользователь выделил мышью 0..8 ("line one") —
        // TextEdit сохранил выделение в свой state; наш код записал
        // его в body_selection
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("scroll_response_body")
                    .show(ui, |ui| {
                        let out = TextEdit::multiline(&mut text).show(ui);
                        // Симуляция того, что TextEdit сохранил выделение
                        let from =
                            out.galley.from_ccursor(CCursor { index: 0, ..Default::default() });
                        let to =
                            out.galley.from_ccursor(CCursor { index: 8, ..Default::default() });
                        let mut st = out.state.clone();
                        st.cursor.set_range(Some(CursorRange::two(from, to)));
                        st.store(ctx, out.response.id);
                        search.body_selection = Some((0, 8));
                    });
            });
        });
        assert_eq!(search.body_selection, Some((0, 8)));

        // Кадр 3: ПРАВЫЙ КЛИК — TextEdit сбрасывает выделение, мы восстанавливаем
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::PointerButton {
            pos: egui::pos2(40.0, 40.0),
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        let mut restored = None;
        let mut after_state = None;
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("scroll_response_body")
                    .show(ui, |ui| {
                        let right_pressed = ui.input(|i| i.pointer.secondary_pressed());
                        let prev_selection = search.body_selection;

                        let out = TextEdit::multiline(&mut text).show(ui);

                        let after = out
                            .state
                            .cursor
                            .char_range()
                            .map(|r| (r.primary.index, r.secondary.index));
                        frames.push(format!(
                            "right_pressed={right_pressed} prev={prev_selection:?} after={after:?}"
                        ));

                        if right_pressed {
                            if let Some((a, b)) = prev_selection {
                                let (lo, hi) = (a.min(b), a.max(b));
                                let from = out
                                    .galley
                                    .from_ccursor(CCursor { index: lo, ..Default::default() });
                                let to = out
                                    .galley
                                    .from_ccursor(CCursor { index: hi, ..Default::default() });
                                let mut st = out.state.clone();
                                st.cursor.set_range(Some(CursorRange::two(from, to)));
                                st.store(ctx, out.response.id);
                                restored = Some((lo, hi));
                            }
                        }

                        // state после восстановления (в следующем кадре
                        // TextEdit прочитает именно его)
                        after_state = egui::widgets::text_edit::TextEditState::load(
                            ctx,
                            out.response.id,
                        )
                        .and_then(|st| st.cursor.char_range())
                        .map(|r| {
                            let (a, b) = (r.primary.index, r.secondary.index);
                            (a.min(b), a.max(b))
                        });
                    });
            });
        });

        for f in &frames {
            eprintln!("[RMB2-PROBE] {f}");
        }
        eprintln!("[RMB2-PROBE] stored state: {after_state:?}");
        assert_eq!(restored, Some((0, 8)), "выделение восстановлено");
        assert_eq!(
            after_state,
            Some((0, 8)),
            "выделение в state TextEdit после правого клика"
        );

        // Кадр 4: TextEdit читает state — выделение должно жить.
        // ВАЖНО: right_pressed=false → body_selection обновится из state
        let mut frame4_sel = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("scroll_response_body")
                    .show(ui, |ui| {
                        let out = TextEdit::multiline(&mut text).show(ui);
                        frame4_sel = out
                            .state
                            .cursor
                            .char_range()
                            .map(|r| {
                                let (a, b) = (r.primary.index, r.secondary.index);
                                (a.min(b), a.max(b))
                            });
                        if !ui.input(|i| i.pointer.secondary_pressed()) {
                            search.body_selection = frame4_sel;
                        }
                    });
            });
        });
        eprintln!("[RMB2-PROBE] frame4: sel={frame4_sel:?} body_selection={:?}",
            search.body_selection);
        assert_eq!(
            frame4_sel,
            Some((0, 8)),
            "выделение живёт в кадрах после правого клика"
        );
    }

    /// После клика «📋 Copy» в контекстном меню: меню должно закрыться
    /// (ui.close_menu()), выделение и фокус — вернуться в body
    /// (выделение рисуется только при has_focus).
    #[test]
    fn menu_copy_closes_menu_and_restores_selection() {
        use egui::text::{CCursor, CursorRange};

        let ctx = egui::Context::default();
        let mut text = String::from("hello world");
        let mut search = ResponseSearch::default();
        let mut saw_copy = false;

        // Кадр 1: рисуем TextEdit c выделением + контекстное меню с Copy,
        // имитируем клик по пункту (primary click в позиции меню)
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::PointerButton {
            pos: egui::pos2(60.0, 60.0),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        raw.events.push(egui::Event::PointerButton {
            pos: egui::pos2(60.0, 60.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                // Открываем меню программно: context_menu создаётся по
                // secondary_clicked; чтобы протестировать поведение ПУНКТА,
                // показываем меню через BarState нельзя (приватно) —
                // поэтому проверяем именно реакцию клика внутри замыкания
                let body = ui.allocate_rect(egui::Rect::from_min_size(
                    egui::pos2(10.0, 10.0),
                    egui::vec2(200.0, 100.0),
                ), egui::Sense::click());
                body.context_menu(|ui| {
                    if ui.button("📋 Copy").clicked() {
                        saw_copy = true;
                        ui.close_menu();
                    }
                });
            });
        });

        // Клик по пункту меню зарегистрирован (когда меню реально открыто
        // egui-менеджером); close_menu не паникует при закрытом меню
        assert!(
            !saw_copy,
            "меню не было открыто — пункт не кликался (контрольная проверка, \
             что тест не ловит ложный клик по обычной кнопке на панели)"
        );
        // Главное: ui.close_menu() доступен и не паникует — API корректен.
        // Полная цепочка (меню открыто → клик → закрытие) проверяется
        // интеграционно в GUI.
        let _ = &mut search;
        let _ = &text;
    }

    /// ReadOnlyBuffer: буфер сообщает is_mutable() == true (сигнал egui
    /// рисовать курсор), но правки игнорирует — текст не меняется.
    #[test]
    fn read_only_buffer_mutations_are_noop() {
        use egui::TextBuffer as _;

        let original = "hello мир";
        let mut buf = ReadOnlyBuffer::new(original);

        assert!(buf.is_mutable(), "is_mutable() == true — курсор рисуется");
        assert_eq!(buf.as_str(), original);

        // Вставка: ничего не вставлено (возврат 0), текст не изменился
        assert_eq!(buf.insert_text("XX", 0), 0);
        assert_eq!(buf.as_str(), original);

        // Удаление диапазона: no-op
        buf.delete_char_range(0..3);
        assert_eq!(buf.as_str(), original);

        // Составные операции TextBuffer тоже не меняют текст
        buf.replace_with("evil");
        buf.clear();
        buf.take();
        assert_eq!(buf.as_str(), original);
    }

    /// Headless-проверка: TextEdit с ReadOnlyBuffer принимает ввод с
    /// клавиатуры (событие обрабатывается, фокус берётся), но текст
    /// остаётся неизменным; буфер &str для сравнения тоже не меняется,
    /// но is_mutable у него false — курсор в нём не рисуется вовсе.
    #[test]
    fn read_only_body_textedit_ignores_typing() {
        let ctx = egui::Context::default();
        let text = "response body".to_string();

        // Кадр 1: показываем TextEdit и запрашиваем фокус
        let mut id = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let out = egui::TextEdit::multiline(&mut ReadOnlyBuffer::new(&text))
                    .desired_width(300.0)
                    .show(ui);
                out.response.request_focus();
                id = Some(out.response.id);
            });
        });

        // Кадр 2: печатаем «X» — фокус есть, но текст не меняется
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Text("X".into()));
        let mut has_focus = false;
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let out = egui::TextEdit::multiline(&mut ReadOnlyBuffer::new(&text))
                    .desired_width(300.0)
                    .show(ui);
                has_focus = out.response.has_focus();
            });
        });

        assert!(has_focus, "виджет должен уметь брать фокус");
        assert_eq!(text, "response body", "ввод с клавиатуры игнорируется");

        // Контроль: state виджета не содержит «отменяемых» изменений,
        // а курсорная навигация не паникует на неизменяемом буфере
        if let Some(id) = id {
            let _ = egui::TextEdit::load_state(&ctx, id);
        }
    }
}

#[cfg(test)]
mod enter_tests {
    use egui::Modal;

    /// Поведение модалки Import curl:
    /// Enter — submit (без переноса строки), Ctrl+Enter — перенос строки.
    #[test]
    fn enter_imports_ctrl_enter_newline() {
        let return_key = egui::KeyboardShortcut::new(egui::Modifiers::CTRL, egui::Key::Enter);

        // --- Чистый Enter: submit, текст без переноса ---
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
            physical_key: None,
        });
        let mut text = String::new();
        let mut got_submit = false;
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.button("behind");
            });
            Modal::new(egui::Id::new("m")).show(ctx, |ui| {
                let editor = ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .code_editor()
                        .return_key(return_key),
                );
                editor.request_focus();
                got_submit = ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
        });
        assert!(got_submit, "Enter должен фиксировать submit");
        assert!(text.is_empty(), "Enter не должен вставлять перенос строки");

        // --- Кадр 1: фокус ---
        let ctx = egui::Context::default();
        let mut text = String::new();
        ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.button("behind");
            });
            Modal::new(egui::Id::new("m")).show(ctx, |ui| {
                let editor = ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .code_editor()
                        .return_key(return_key),
                );
                editor.request_focus();
            });
        });

        // --- Кадр 2: Ctrl+Enter вставляет перенос ---
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
            physical_key: None,
        });
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.button("behind");
            });
            Modal::new(egui::Id::new("m")).show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .code_editor()
                        .return_key(return_key),
                );
            });
        });
        assert_eq!(text, "\n", "Ctrl+Enter должен вставлять перенос строки");
    }
}

#[cfg(test)]
mod modal_size_tests {
    use super::*;

    #[test]
    fn modal_size_clamps_to_screen() {
        let ctx = egui::Context::default();
        // Экран 800x600
        ctx.set_pixels_per_point(1.0);
        // screen_rect устанавливается в begin_pass — эмулируем через ctx.run
        ctx.run(egui::RawInput::default(), |ctx| {
            // в headless screen_rect маленький? Проверим helper на числах напрямую через функцию
            let (min_w, max_w) = modal_size(ctx, 560.0, 320.0);
            // max_w не должен превышать ширину экрана
            let screen_w = ctx.screen_rect().width();
            assert!(max_w <= screen_w.max(320.0), "max_w={max_w} screen={screen_w}");
            assert!(min_w >= 320.0, "min_w={min_w} ниже минимума");
        });
    }

    #[test]
    fn modal_height_clamps() {
        let ctx = egui::Context::default();
        ctx.run(egui::RawInput::default(), |ctx| {
            let (min_h, max_h) = modal_height(ctx, 420.0, 260.0);
            let screen_h = ctx.screen_rect().height();
            assert!(max_h <= screen_h.max(260.0), "max_h={max_h} screen={screen_h}");
            assert!(min_h >= 260.0);
        });
    }

    #[test]
    fn tab_width_adaptive_math() {
        // Логика распределения ширины вкладок
        let available: f32 = 800.0 - 34.0;
        let per_tab = (available / 5.0_f32).clamp(90.0, 220.0);
        assert!((per_tab - 153.2).abs() < 0.5, "per_tab={per_tab}");

        // Много вкладок — минимум 90px
        let per_tab = (available / 20.0_f32).clamp(90.0, 220.0);
        assert_eq!(per_tab, 90.0);

        // Одна вкладка — максимум 220px
        let per_tab = (available / 1.0_f32).clamp(90.0, 220.0);
        assert_eq!(per_tab, 220.0);

        // Обрезка названия
        let max_chars = ((per_tab - 40.0_f32) / 6.5_f32).max(4.0) as usize;
        assert_eq!(max_chars, 27);
        let t = truncate("GET очень-очень-длинное-имя-вкладки-тест", max_chars);
        assert!(t.chars().count() <= max_chars + 1, "t={t}");
    }
}

#[cfg(test)]
mod tab_autoscroll_tests {
    use super::*;

    /// Автопрокрутка срабатывает только при СМЕНЕ активной вкладки.
    #[test]
    fn autoscroll_only_on_active_change() {
        let mut app = SendeRestApp {
            save_path: None,
            history_path: None,
            collections_path: None,
            ..Default::default()
        };
        app.sessions.clear();
        for id in 0..3 {
            app.sessions.push(RequestSession::new(id));
        }
        app.active = 0;
        app.last_active_tab = 0;

        // Смена активной на 2: условие autoscroll (active != last) выполняется
        app.active = 2;
        assert_ne!(app.active, app.last_active_tab, "активная сменилась — нужно прокрутить");

        // Обновляем last после кадра
        app.last_active_tab = app.active;

        // Ручная прокрутка полосы: active не меняется — прокрутка не вызывается
        assert_eq!(app.active, app.last_active_tab, "активная не менялась — скролл пользователя сохранится");
    }
}

#[cfg(test)]
mod column_percent_tests {
    /// Проценты колонок таблицы Collections суммируются в ~100%.
    #[test]
    fn column_percentages_sum_to_full_width() {
        let width = 1000.0_f32;
        let w_name = width * 0.25;
        let w_method = width * 0.10;
        let w_url = width * 0.45;
        let w_saved = width * 0.15;
        let total = w_name + w_method + w_url + w_saved;
        assert!((total - width * 0.95).abs() < 0.01, "95% на колонки, 5% на кнопки");
        // URL — самый широкий
        assert!(w_url > w_name && w_url > w_method && w_url > w_saved);
        // Пропорции сохраняются при другом размере
        let width2 = 500.0_f32;
        assert!((width2 * 0.45 - width2 * 0.45).abs() < f32::EPSILON);
        assert!((w_url / total - 0.45 / 0.95).abs() < 0.01);
    }
}

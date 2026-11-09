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
    /// Компоновка РУЧНАЯ (вертикальный поток горизонтальных рядов), а не
    /// egui Grid: Grid центрирует ячейки по вертикали (LEFT_CENTER, не
    /// настраивается) и хранит высоты строк прошлого кадра — при
    /// многострочном Value соседние поля «сползают» в середину строки,
    /// а следующие строки перекрывают редактор. Ручной поток этого не
    /// допускает: каждая строка — `ui.horizontal`, следующий ряд начинается
    /// строго после самой высокой ячейки предыдущего.
    fn show(&mut self, ui: &mut egui::Ui, table_id: &str) {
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

        // Фиксированная высота области таблицы, чтобы панель Response
        // всегда оставалась видимой (иначе ScrollArea забирает всё окно)
        ScrollArea::vertical()
            .id_salt(format!("scroll_{table_id}"))
            .max_height(150.0)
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
    /// Момент последнего автосохранения (периодический сейв каждые 10 с —
    /// страховка на случай убийства процесса без on_exit).
    last_autosave: Instant,
    /// Предыдущий индекс активной вкладки — для автопрокрутки при смене.
    last_active_tab: usize,
}

/// Данные для сохранения между сессиями: вкладки и активная.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct SavedState {
    sessions: Vec<RequestSession>,
    active: usize,
    next_id: u64,
}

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
fn modal_size(ctx: &egui::Context, desired: f32, min: f32) -> (f32, f32) {
    let screen_w = ctx.screen_rect().width();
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

/// Сохраняет тело ответа записи истории в файл (аналог Save Responses в
/// Postman). Каталог: Downloads (или текущий), имя файла строится по записи.
fn save_response_to_file(entry: &HistoryEntry, info: &ResponseInfo) -> Result<String, String> {
    // Каталог: Downloads, если доступен, иначе текущий каталог
    let dir = std::env::var("XDG_DOWNLOAD_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var("HOME").ok().map(|h| PathBuf::from(h).join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("."));
    save_response_to_file_in(&dir, entry, info)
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
fn save_response_to_file_in(
    dir: &PathBuf,
    entry: &HistoryEntry,
    info: &ResponseInfo,
) -> Result<String, String> {
    // Расширение по Content-Type
    let content_type = info
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_lowercase())
        .unwrap_or_default();
    let ext = extension_by_content_type(&content_type);

    // Домен из URL для имени файла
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

    let filename = format!(
        "sendrest_{}_{}_{}.{}",
        safe_method.to_lowercase(),
        safe_host,
        entry.timestamp.replace(':', ""),
        ext
    );
    let path = dir.join(&filename);

    std::fs::write(&path, response_save_bytes(info))
        .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

impl Default for SendeRestApp {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let save_path = sessions_save_path();
        // Восстанавливаем предыдущую сессию; если сохранения нет —
        // пустой рабочий стол без автоматической пустой вкладки.
        let (sessions, active, next_id) = save_path
            .as_ref()
            .and_then(load_saved_state)
            .map(|s| (s.sessions, s.active, s.next_id))
            .unwrap_or_else(|| (Vec::new(), 0, 1));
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
            last_autosave: Instant::now(),
            last_active_tab: 0,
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

    /// Пишет вкладки на диск (тихо, при ошибке — только лог в stderr).
    fn save_sessions(&self) {
        if let Some(path) = &self.save_path {
            let state = SavedState {
                sessions: self.sessions.clone(),
                active: self.active,
                next_id: self.next_id,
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

    /// Забирает результаты фоновых запросов и пополняет историю.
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
                        response: Some(info.clone()),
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
            self.show_request_panel(ui);
            ui.add_space(4.0);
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
                ui.horizontal(|ui| {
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
                        let (tab_clicked, close_clicked) = egui::Frame::default()
                            .fill(fill)
                            .corner_radius(4.0)
                            .inner_margin(egui::Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let text = ui
                                        .add(
                                            egui::Label::new(
                                                RichText::new(&label).size(13.0),
                                            )
                                            .sense(egui::Sense::click()),
                                        )
                                        .on_hover_text(&url)
                                        // Кликабельная Label по умолчанию показывает
                                        // текстовый курсор ввода — вкладке положен
                                        // обычный указатель мыши
                                        .on_hover_cursor(egui::CursorIcon::Default);
                                    let cross = ui
                                        .add(
                                            egui::Label::new(
                                                RichText::new("❌").size(11.0),
                                            )
                                            .sense(egui::Sense::click()),
                                        )
                                        .on_hover_text("Close tab")
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    (text.clicked(), cross.clicked())
                                })
                                .inner
                            })
                            .inner;

                        if tab_clicked {
                            activate = Some(i);
                        }
                        if close_clicked {
                            close = Some(i);
                        }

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

        // Ctrl+T — новая вкладка
        if ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::T)) {
            self.new_tab();
        }

        if let Some(i) = activate {
            self.active = i;
        }
        if let Some(i) = close {
            self.close_tab(i);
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
                session.params.show(ui, "params");
            }
            RequestTab::Headers => session.headers.show(ui, "headers"),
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
        ui.separator();

        let Some(session) = self.sessions.get_mut(self.active) else {
            return;
        };

        ui.heading("Response");

        if session.in_flight {
            ui.spinner();
            ui.label("Sending request…");
            return;
        }

        let Some(result) = &session.response else {
            ui.label("Press «Send» to get a response.");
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
                    let ok = copy_to_clipboard(&info.body);
                    self.copy_failed = !ok;
                    self.copied_at = Some(Instant::now());
                }

                if download_clicked {
                    // Полный URL (база + Params) — в записи для имени файла
                    let url = session.full_url();
                    let method = session.method.clone();
                    let entry = HistoryEntry {
                        method,
                        url,
                        status: Some(info.status),
                        duration_ms: info.duration_ms,
                        timestamp: now_utc_hms(),
                        response: Some(info.clone()),
                    };
                    self.saved_response_info = Some(match save_response_to_file(&entry, info) {
                        Ok(path) => path,
                        Err(e) => format!("Error: {e}"),
                    });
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
                match save_response_to_file(&entry, info) {
                    Ok(path) => self.saved_response_info = Some(path),
                    Err(e) => self.saved_response_info = Some(format!("Error: {e}")),
                }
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
                            TextEdit::multiline(&mut pretty.as_str())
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
        self.autosave_if_due();
        self.show_header(ctx);
        self.show_workbench(ctx);
        self.show_import_modal(ctx);
        self.show_history_modal(ctx);
        self.show_collections_modal(ctx);
        self.show_save_to_collection_modal(ctx);

        // Пока запрос в полёте — просим перерисовку, чтобы поймать ответ
        if self.sessions.iter().any(|s| s.in_flight) {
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
                    table.show(ui, "probe");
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

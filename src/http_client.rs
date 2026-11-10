use std::time::Instant;

/// HTTP-запрос, собранный из UI или парсера curl.
#[derive(Debug, Clone, Default)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub basic_auth: Option<(String, String)>,
}

/// Метаданные ответа для строки статуса под URL.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ResponseInfo {
    pub status: u16,
    pub reason: String,
    pub duration_ms: u128,
    pub size_bytes: usize,
    pub headers: Vec<(String, String)>,
    /// Тело как текст: UTF-8 либо декодированное по charset из Content-Type.
    /// Для бинарных ответов (xlsx/docx/png…) содержит потерянные символы —
    /// для скачивания файла использовать [`ResponseInfo::raw_body`].
    pub body: String,
    /// Исходные байты тела ответа (без декодирования) — для сохранения
    /// бинарных файлов без повреждений. Пустой = нет бинарных данных.
    #[serde(default)]
    pub raw_body: Vec<u8>,
}

/// Результат отправки запроса.
pub type ResponseResult = Result<ResponseInfo, String>;

/// Проверяет, что заголовок можно отправить: имя — видимый ASCII без «:»,
/// значение — видимый ASCII + таб. HTTP-заголовки по стандарту (RFC 9110)
/// не допускают кириллицу и другие не-ASCII символы, а также управляющие
/// байты (защита и от header injection через «\n»); reqwest отклонил бы
/// такой заголовок невнятной ошибкой уже при отправке — валидируем заранее
/// с понятным сообщением.
pub fn validate_header(name: &str, value: &str) -> Result<(), String> {
    let name_valid = !name.is_empty()
        && !name.contains(':')
        && name.bytes().all(|b| (0x21..=0x7E).contains(&b));
    if !name_valid {
        return Err(format!(
            "Invalid header name \"{name}\": header names must contain only visible ASCII characters (no Cyrillic, spaces or control characters)"
        ));
    }
    let value_valid = value
        .bytes()
        .all(|b| b == b'\t' || (0x20..=0x7E).contains(&b));
    if !value_valid {
        return Err(format!(
            "Invalid value for header \"{name}\": header values must contain only visible ASCII characters (no Cyrillic or control characters)"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod error_chain_tests {
    use super::error_chain;
    use std::error::Error;
    use std::fmt;

    /// Трехуровневая ошибка, имитирующая reqwest -> hyper-util -> io::Error.
    #[derive(Debug)]
    struct Outer;
    impl fmt::Display for Outer {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "error sending request")
        }
    }
    impl Error for Outer {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&Middle)
        }
    }

    #[derive(Debug)]
    struct Middle;
    impl fmt::Display for Middle {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "dns error")
        }
    }
    impl Error for Middle {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&Root)
        }
    }

    #[derive(Debug)]
    struct Root;
    impl fmt::Display for Root {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "failed to lookup address information: Temporary failure in name resolution")
        }
    }
    impl Error for Root {}

    #[test]
    fn error_chain_contains_root_cause() {
        let text = error_chain(&Outer);
        assert_eq!(
            text,
            "error sending request: dns error: failed to lookup address \
             information: Temporary failure in name resolution"
        );
    }

    #[test]
    fn error_chain_of_single_error_has_no_separators() {
        assert_eq!(error_chain(&Root), Root.to_string());
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;

    /// Реальный HTTPS-запрос через send_request — в debug И в release
    /// (`cargo test --release`). Проверяет, что rustls/reqwest работают
    /// под оптимизацией (диагностика «ошибки сети» в релизных сборках).
    #[test]
    #[ignore] // требует доступа в интернет; запускается вручную: cargo test --release -- --ignored
    fn release_real_https_request() {
        let request = HttpRequest {
            method: "GET".into(),
            url: "https://httpbin.org/get".into(),
            ..Default::default()
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = runtime.block_on(send_request(request));
        match &result {
            Ok(info) => println!("OK: статус {} за {} мс", info.status, info.duration_ms),
            Err(e) => panic!("Ошибка сети: {e}"),
        }
        result.expect("запрос должен завершиться успехом");
    }
}

/// Отправляет запрос асинхронно. Вызывается из tokio-таска.
pub async fn send_request(request: HttpRequest) -> ResponseResult {
    let start = Instant::now();

    let method = reqwest::Method::from_bytes(request.method.as_bytes())
        .map_err(|e| format!("Некорректный HTTP-метод «{}»: {e}", request.method))?;

    let url = reqwest::Url::parse(&request.url)
        .map_err(|e| format!("Некорректный URL «{}»: {e}", request.url))?;

    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        // Отдельный таймаут на установку соединения (DNS + TCP): без него
        // недоступный хост держит пользователя в неведении все 30 секунд.
        .connect_timeout(std::time::Duration::from_secs(10))
        .danger_accept_invalid_certs(true)
        .build()
        .map_err(|e| format!("Не удалось создать HTTP-клиент: {e}"))?
        .request(method, url);

    for (key, value) in &request.headers {
        builder = builder.header(key, value);
    }

    if let Some((user, pass)) = &request.basic_auth {
        builder = builder.basic_auth(user, Some(pass));
    }

    if let Some(body) = &request.body {
        builder = builder.body(body.clone());
    }

    let response = builder
        .send()
        .await
        .map_err(|e| {
            // Display у reqwest показывает только «error sending request for url (…)»,
            // а реальная причина (dns error, connection refused, network unreachable и
            // т.п.) лежит глубже — в цепочке source(). Собираем её целиком, иначе
            // диагностика на других машинах невозможна.
            let chain = error_chain(&e);
            eprintln!("[SendeREST] запрос не удался: {chain}");
            format!("Ошибка сети: {chain}")
        })?;

    let status = response.status().as_u16();
    let reason = {
        let canonical = response.status().canonical_reason().unwrap_or("");
        // reqwest хранит гиперболизированный статус; берём только причину
        canonical.to_string()
    };

    let mut headers: Vec<(String, String)> = Vec::new();
    for (name, value) in response.headers() {
        let value = value.to_str().map(str::to_string).unwrap_or_default();
        headers.push((name.as_str().to_string(), value));
    }

    let body_bytes = response
        .bytes()
        .await
        .map_err(|e| format!("Не удалось прочитать тело ответа: {e}"))?;
    let size_bytes = body_bytes.len();
    let duration_ms = start.elapsed().as_millis();

    // Декодируем тело: сначала пробуем UTF-8, при неудаче — charset из Content-Type.
    // Исходные байты сохраняем отдельно — они нужны для скачивания бинарных
    // файлов (xlsx, docx, pdf, картинки) без повреждения декодированием.
    //
    // ВАЖНО про память: бинарные тела (zip, xlsx, png…) НЕ декодируются в текст.
    // String::from_utf8_lossy превращал бы каждый битый байт в U+FFFD (3 байта
    // UTF-8), раздувая 2 МБ архив до ~6 МБ строки; а галлея egui хранит ~100
    // байт на символ (Glyph + mesh) — миллионы мусорных символов съедали
    // сотни МБ ОЗУ. Вместо декодирования — короткий placeholder.
    let is_text = std::str::from_utf8(&body_bytes).is_ok();
    let body = if is_text {
        // Валидный UTF-8: Bytes→String без копирования байтов
        // (Bytes перемещает ссылку, аллокации нет)
        String::from_utf8(body_bytes.to_vec())
            .expect("проверено is_text выше")
    } else {
        let content_type = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(_, v)| v.to_lowercase())
            .unwrap_or_default();
        // У текстовых кодировок (windows-1251 и т.п.) декодируем по charset;
        // известные бинарные типы и неизвестный мусор — placeholder
        if content_type.contains("charset=")
            && !content_type.contains("octet-stream")
            && !content_type.contains("zip")
        {
            decode_with_charset(&body_bytes, &headers)
        } else {
            format!(
                "[binary data: {} bytes — use «Download» to save the file]",
                body_bytes.len()
            )
        }
    };

    Ok(ResponseInfo {
        status,
        reason,
        duration_ms,
        size_bytes,
        headers,
        body,
        // Храним сырые байты только для нетекстовых тел — текстовые и так
        // точно представлены в body, а дублирование раздувает history.json
        // Bytes -> Vec<u8>: копия неизбежна (Bytes — ref-counted slice),
        // но это единственная копия сырых байт
        raw_body: if is_text { Vec::new() } else { body_bytes.to_vec() },
    })
}

/// Разворачивает цепочку ошибок (error -> source -> source …) в текст вида
/// «корневая ошибка: причина: причина». Display у reqwest/hyper печатает
/// только общий заголовок, а настоящая причина (от ОС: «connection refused»,
/// «Name or service not known» и т.п.) доступна только через source().
fn error_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut parts = vec![e.to_string()];
    let mut current = e.source();
    while let Some(src) = current {
        parts.push(src.to_string());
        current = src.source();
    }
    parts.join(": ")
}

/// Резервное декодирование не-UTF-8 тела по параметру charset из Content-Type.
fn decode_with_charset(bytes: &[u8], headers: &[(String, String)]) -> String {
    let charset = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .and_then(|(_, v)| {
            v.split(';')
                .find_map(|p| p.trim().strip_prefix("charset="))
                .map(str::trim)
                .map(str::to_lowercase)
        });

    match charset.as_deref() {
        Some("windows-1251") | Some("cp1251") => {
            encoding_rs::WINDOWS_1251.decode(bytes).0.into_owned()
        }
        Some("koi8-r") => encoding_rs::KOI8_R.decode(bytes).0.into_owned(),
        Some("iso-8859-1") | Some("latin1") => {
            encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned()
        }
        Some("utf-16") | Some("utf-16le") => encoding_rs::UTF_16LE.decode(bytes).0.into_owned(),
        Some("utf-16be") => encoding_rs::UTF_16BE.decode(bytes).0.into_owned(),
        // Неизвестная кодировка — показываем как есть с заменой битых символов
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

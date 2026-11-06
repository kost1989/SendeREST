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
#[derive(Debug, Clone)]
pub struct ResponseInfo {
    pub status: u16,
    pub reason: String,
    pub duration_ms: u128,
    pub size_bytes: usize,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// Результат отправки запроса.
pub type ResponseResult = Result<ResponseInfo, String>;

/// Отправляет запрос асинхронно. Вызывается из tokio-таска.
pub async fn send_request(request: HttpRequest) -> ResponseResult {
    let start = Instant::now();

    let method = reqwest::Method::from_bytes(request.method.as_bytes())
        .map_err(|e| format!("Некорректный HTTP-метод «{}»: {e}", request.method))?;

    let url = reqwest::Url::parse(&request.url)
        .map_err(|e| format!("Некорректный URL «{}»: {e}", request.url))?;

    let mut builder = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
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
        .map_err(|e| format!("Ошибка сети: {e}"))?;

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

    // Декодируем тело: сначала пробуем UTF-8, при неудаче — charset из Content-Type
    let body = match String::from_utf8(body_bytes.to_vec()) {
        Ok(text) => text,
        Err(_) => decode_with_charset(&body_bytes, &headers),
    };

    Ok(ResponseInfo {
        status,
        reason,
        duration_ms,
        size_bytes,
        headers,
        body,
    })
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

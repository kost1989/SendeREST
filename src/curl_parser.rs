use crate::http_client::HttpRequest;

/// Результат разбора команды curl.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedCurl {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub body_content_type: Option<String>,
    pub basic_auth: Option<(String, String)>,
}

/// Разбирает команду curl (bash/cmd/PowerShell) в структуру запроса.
pub fn parse_curl(input: &str) -> Result<ParsedCurl, String> {
    let tokens = tokenize(input);
    if tokens.is_empty() {
        return Err("Пустая команда curl".to_string());
    }

    // Пропускаем имя программы (curl, /usr/bin/curl, curl.exe)
    let start = if tokens[0].ends_with("curl") { 1 } else { 0 };
    if start >= tokens.len() {
        return Err("В команде не указан URL".to_string());
    }

    let mut method: Option<String> = None;
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut body_parts: Vec<String> = Vec::new();
    let mut content_type: Option<String> = None;
    let mut basic_auth: Option<(String, String)> = None;
    let mut url: Option<String> = None;
    let mut force_get = false;

    let mut i = start;
    while i < tokens.len() {
        let token = tokens[i].clone();

        if token.starts_with('-') && token.len() > 1 {
            let (flag, inline) = split_flag(&token);

            match flag.as_str() {
                "-X" | "--request" => {
                    method = Some(take_value(&flag, inline, &tokens, &mut i)?);
                }
                "-I" | "--head" => {
                    method = Some("HEAD".to_string());
                }
                "-G" | "--get" => {
                    force_get = true;
                }
                "-H" | "--header" => {
                    let value = take_value(&flag, inline, &tokens, &mut i)?;
                    if let Some((key, val)) = value.split_once(':') {
                        let key = key.trim();
                        let val = val.trim();
                        if !key.is_empty() {
                            if key.eq_ignore_ascii_case("content-type") {
                                content_type = Some(val.to_string());
                            }
                            headers.push((key.to_string(), val.to_string()));
                        }
                    }
                }
                "-d" | "--data" | "--data-raw" | "--data-ascii" | "--data-binary"
                | "--data-urlencode" | "-F" | "--form" => {
                    let value = take_value(&flag, inline, &tokens, &mut i)?;
                    // Несколько -d склеиваются через &, как делает curl
                    if !body_parts.is_empty() {
                        body_parts.push("&".to_string());
                    }
                    body_parts.push(value);
                    if flag == "-F" || flag == "--form" {
                        if content_type.is_none() {
                            content_type = Some("multipart/form-data".to_string());
                        }
                    }
                }
                "-u" | "--user" => {
                    let value = take_value(&flag, inline, &tokens, &mut i)?;
                    basic_auth = Some(match value.split_once(':') {
                        Some((user, pass)) => (user.to_string(), pass.to_string()),
                        None => (value, String::new()),
                    });
                }
                "-A" | "--user-agent" => {
                    let value = take_value(&flag, inline, &tokens, &mut i)?;
                    headers.push(("User-Agent".to_string(), value));
                }
                "-e" | "--referer" => {
                    let value = take_value(&flag, inline, &tokens, &mut i)?;
                    headers.push(("Referer".to_string(), value));
                }
                "-b" | "--cookie" => {
                    let value = take_value(&flag, inline, &tokens, &mut i)?;
                    headers.push(("Cookie".to_string(), value));
                }
                "--url" => {
                    url = Some(take_value(&flag, inline, &tokens, &mut i)?);
                }
                f if IGNORE_VALUE_FLAGS.contains(&f) => {
                    // Известный флаг со значением, который мы не используем — потребляем значение
                    take_value(&flag, inline, &tokens, &mut i)?;
                }
                _ => {
                    // Неизвестный флаг — игнорируем (считаем булевым)
                }
            }
        } else if url.is_none() {
            // Первый аргумент без дефиса — это URL
            url = Some(token);
        }

        i += 1;
    }

    let mut url = url.ok_or_else(|| "В команде не указан URL".to_string())?;
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(format!("Неподдерживаемая схема URL: {url}"));
    }

    // Заголовки curl должны быть валидными HTTP-заголовками: кириллица и
    // прочие не-ASCII/управляющие символы в имени или значении запрещены
    for (name, value) in &headers {
        crate::http_client::validate_header(name, value)
            .map_err(|e| format!("Invalid header in curl command: {e}"))?;
    }

    // curl -G переносит -d данные в query string
    if force_get && !body_parts.is_empty() {
        if let Ok(mut parsed) = reqwest::Url::parse(&url) {
            let body = body_parts.join("&");
            parsed.set_query(Some(&body));
            url = parsed.to_string();
            body_parts.clear();
        }
    }

    let body = if body_parts.is_empty() {
        None
    } else {
        Some(body_parts.join(""))
    };

    let method = method
        .unwrap_or_else(|| {
            if body.is_some() {
                "POST".to_string()
            } else {
                "GET".to_string()
            }
        })
        .to_uppercase();

    // curl при -d по умолчанию отправляет form-urlencoded
    if content_type.is_none() && body.is_some() {
        content_type = Some("application/x-www-form-urlencoded".to_string());
    }

    Ok(ParsedCurl {
        method,
        url,
        headers,
        body,
        body_content_type: content_type,
        basic_auth,
    })
}

/// Преобразует ParsedCurl в запрос для отправки.
impl From<ParsedCurl> for HttpRequest {
    fn from(p: ParsedCurl) -> Self {
        HttpRequest {
            method: p.method,
            url: p.url,
            headers: p.headers,
            body: p.body,
            basic_auth: p.basic_auth,
        }
    }
}

/// Флаги curl, которые принимают отдельное значение, но нами не используются.
const IGNORE_VALUE_FLAGS: &[&str] = &[
    "-o", "--output", "-x", "--proxy", "--proxy-user", "-m", "--max-time",
    "--connect-timeout", "--retry", "--retry-delay", "--retry-max-time", "--resolve",
    "--cacert", "--capath", "--cert", "--cert-type", "--key", "--key-type",
    "--interface", "--noproxy", "--limit-rate", "-z", "--time-cond", "-D",
    "--dump-header", "-c", "--cookie-jar", "-w", "--write-out", "-K", "--config",
    "--preproxy", "--socks5", "--socks4", "--tls-max", "--ciphers", "--keepalive-time",
    "--speed-time", "--speed-limit", "-y", "-Y", "--expect100-timeout",
    "--max-filesize", "--proto", "--proto-redir", "--random-file", "--egd-file",
];

/// Короткие флаги, требующие значения (для разбора склеенной формы вроде `-XPOST`).
const SHORT_VALUE_FLAGS: &[char] = &[
    'X', 'H', 'd', 'u', 'b', 'A', 'e', 'F', 'm', 'o', 'x', 'D', 'c', 'z', 'T',
    'y', 'Y', 'w', 'K', 'Q', 'J', 'C',
];

/// Разделяет токен флага на имя флага и «приклеенное» значение (`-XPOST`, `--header=...`).
fn split_flag(token: &str) -> (String, Option<String>) {
    if let Some(rest) = token.strip_prefix("--") {
        if let Some((name, value)) = rest.split_once('=') {
            return (format!("--{name}"), Some(value.to_string()));
        }
        (token.to_string(), None)
    } else {
        let chars: Vec<char> = token.chars().skip(1).collect();
        if chars.len() > 1 && SHORT_VALUE_FLAGS.contains(&chars[0]) {
            (
                format!("-{}", chars[0]),
                Some(chars[1..].iter().collect()),
            )
        } else {
            // Булевый флаг или кластер булевых флагов (-sS, -vL и т.п.)
            (token.to_string(), None)
        }
    }
}

/// Берёт значение флага: либо приклеенное, либо следующий токен.
fn take_value(
    flag: &str,
    inline: Option<String>,
    tokens: &[String],
    i: &mut usize,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value);
    }
    *i += 1;
    tokens
        .get(*i)
        .cloned()
        .ok_or_else(|| format!("Флаг {flag} требует значение"))
}

/// Токенизация командной строки с учётом одинарных/двойных кавычек и экранирования.
/// Понимает переносы строк с `\` (bash), кавычки bash/cmd/PowerShell.
fn tokenize(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            '\'' => {
                // В одинарных кавычках bash нет экранирования
                has_token = true;
                for c2 in chars.by_ref() {
                    if c2 == '\'' {
                        break;
                    }
                    current.push(c2);
                }
            }
            '"' => {
                has_token = true;
                while let Some(c2) = chars.next() {
                    match c2 {
                        '"' => break,
                        '\\' => {
                            if let Some(&next) = chars.peek() {
                                if matches!(next, '"' | '\\' | '$' | '`' | '\n') {
                                    chars.next();
                                    if next != '\n' {
                                        current.push(next);
                                    }
                                } else {
                                    current.push('\\');
                                }
                            }
                        }
                        _ => current.push(c2),
                    }
                }
            }
            '\\' => {
                has_token = true;
                if let Some(next) = chars.next() {
                    // `\<перевод строки>` — перенос команды, не часть токена
                    if next != '\n' {
                        current.push(next);
                    }
                }
            }
            _ => {
                current.push(c);
                has_token = true;
            }
        }
    }

    if has_token {
        tokens.push(current);
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_get() {
        let p = parse_curl("curl https://api.example.com/users").unwrap();
        assert_eq!(p.method, "GET");
        assert_eq!(p.url, "https://api.example.com/users");
        assert!(p.body.is_none());
        assert!(p.headers.is_empty());
    }

    #[test]
    fn post_with_headers_and_body() {
        let p = parse_curl(
            r#"curl -X POST https://api.example.com/users -H "Content-Type: application/json" -H 'Authorization: Bearer token' -d '{"name": "Ivan"}'"#,
        )
        .unwrap();
        assert_eq!(p.method, "POST");
        assert_eq!(
            p.headers[0],
            ("Content-Type".to_string(), "application/json".to_string())
        );
        assert_eq!(p.headers[1].1, "Bearer token");
        assert_eq!(p.body.as_deref(), Some(r#"{"name": "Ivan"}"#));
    }

    #[test]
    fn multiline_with_backslash() {
        let cmd = "curl https://example.com/api \\\n  -H \"X-Test: 1\" \\\n  -d a=1";
        let p = parse_curl(cmd).unwrap();
        assert_eq!(p.url, "https://example.com/api");
        assert_eq!(p.headers[0].0, "X-Test");
        assert_eq!(p.body.as_deref(), Some("a=1"));
    }

    #[test]
    fn escaped_quotes_in_double_quotes() {
        let cmd = "curl -d \"{\\\"a\\\": \\\"b\\\"}\" https://example.com";
        let p = parse_curl(cmd).unwrap();
        assert_eq!(p.body.as_deref(), Some(r#"{"a": "b"}"#));
    }

    #[test]
    fn basic_auth() {
        let p = parse_curl("curl -u admin:s3cret https://example.com").unwrap();
        assert_eq!(p.basic_auth, Some(("admin".to_string(), "s3cret".to_string())));
    }

    #[test]
    fn data_implies_post() {
        let p = parse_curl("curl -d name=test https://example.com").unwrap();
        assert_eq!(p.method, "POST");
        assert_eq!(
            p.body_content_type.as_deref(),
            Some("application/x-www-form-urlencoded")
        );
    }

    #[test]
    fn uppercase_attached_value() {
        let p = parse_curl("curl -XPUT https://example.com").unwrap();
        assert_eq!(p.method, "PUT");
    }

    #[test]
    fn big_g_moves_data_to_query() {
        let p = parse_curl("curl -G -d \"page=2\" https://example.com/items").unwrap();
        assert_eq!(p.method, "GET");
        assert_eq!(p.url, "https://example.com/items?page=2");
        assert!(p.body.is_none());
    }

    #[test]
    fn cookie_and_user_agent() {
        let p = parse_curl(
            "curl -A \"MyAgent/1.0\" -b \"session=abc\" https://example.com",
        )
        .unwrap();
        assert!(p.headers.contains(&("User-Agent".to_string(), "MyAgent/1.0".to_string())));
        assert!(p.headers.contains(&("Cookie".to_string(), "session=abc".to_string())));
    }

    #[test]
    fn unknown_flags_are_ignored() {
        let p = parse_curl("curl -sS -k --compressed https://example.com").unwrap();
        assert_eq!(p.url, "https://example.com");
    }

    #[test]
    fn url_query_preserved() {
        let p = parse_curl("curl \"https://example.com/api?x=1&y=2\"").unwrap();
        assert_eq!(p.url, "https://example.com/api?x=1&y=2");
    }

    #[test]
    fn full_path_program_name() {
        let p = parse_curl("/usr/bin/curl https://example.com").unwrap();
        assert_eq!(p.url, "https://example.com");
    }

    #[test]
    fn invalid_scheme_rejected() {
        assert!(parse_curl("curl ftp://example.com").is_err());
        assert!(parse_curl("curl example.com").is_err());
    }

    #[test]
    fn cyrillic_header_value_rejected() {
        let p = parse_curl(r#"curl -H "X-Test: привет" https://example.com"#);
        assert!(p.is_err(), "кириллица в значении заголовка должна отклоняться");
    }

    #[test]
    fn cyrillic_header_name_rejected() {
        let p = parse_curl(r#"curl -H "Заголовок: value" https://example.com"#);
        assert!(p.is_err(), "кириллица в имени заголовка должна отклоняться");
    }

    #[test]
    fn user_agent_with_cyrillic_rejected() {
        let p = parse_curl(r#"curl -A "Агент/1.0" https://example.com"#);
        assert!(p.is_err(), "кириллица в User-Agent должна отклоняться");
    }

    #[test]
    fn ascii_headers_still_accepted() {
        let p = parse_curl(
            r#"curl -H "X-Test: value-1_2" -A "Agent/1.0" -b "sid=abc" https://example.com"#,
        )
        .unwrap();
        assert_eq!(p.headers.len(), 3);
    }
}

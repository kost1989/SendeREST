# SendeREST

Кроссплатформенный API-клиент с графическим интерфейсом на Rust — альтернатива Postman.
Принимает на вход команды `curl` в разных форматах, раскладывает их по параметрам,
заголовкам и телу запроса, умеет отправлять HTTP/HTTPS запросы и показывать ответ.

## Возможности

- **Интерфейс в стиле Postman** — вкладки запросов, сайдбар History, шапка
  с фирменным оранжевым логотипом.
- **Импорт curl** — при создании новой вкладки (кнопка «＋» или Ctrl+T) открывается
  модальное окно: вставьте команду curl (bash, cmd или PowerShell) и получите
  готовый редактируемый запрос — метод, URL, query-параметры, заголовки, тело,
  Basic Auth, cookies.
- **Конструктор запросов** — вкладки Params / Headers / Body / Auth с таблицами
  «ключ — значение — описание», как в Postman: добавляйте, удаляйте и временно
  отключайте строки. Описание (description) служит подсказкой и в запрос не отправляется.
- **Вкладки запросов** — работайте с несколькими запросами одновременно:
  каждая вкладка хранит свой запрос и ответ.
- **Все HTTP-методы** — GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS, TRACE, CONNECT,
  с цветовой индикацией метода.
- **Отправка запросов** — HTTP и HTTPS (в том числе с самоподписанными сертификатами),
  выполнение в фоновом потоке, интерфейс не подвисает.
- **Просмотр ответа** — статус с цветовой индикацией, время выполнения, размер,
  вкладки Body (с pretty-print JSON) и Headers, кнопка «Copy» для копирования тела
  ответа в буфер обмена.
- **История запросов** — отправленные запросы собираются в сайдбаре; клик открывает
  запрос заново в новой вкладке.
- **Кодировки** — поддержка ответов в windows-1251, koi8-r, utf-16 и других
  не-UTF-8 кодировках.

## Сборка и запуск

Требуется Rust (stable).

```bash
cargo run        # запуск приложения
cargo test       # юнит-тесты парсера и UI-логики
cargo build --release   # оптимизированная сборка
```

> Если `cargo` не в PATH (например, установлен через rustup в `~/.cargo/bin`),
> используйте полный путь: `~/.cargo/bin/cargo run`.

### Готовые сборки (CI)

Проект собирается под три платформы через GitLab CI (`.gitlab-ci.yml`):

| Платформа | Артефакт | Способ |
|---|---|---|
| Linux (Debian/Ubuntu) | `sendrest-linux-amd64.deb` + бинарник | нативная сборка |
| Windows 10/11 | `SendeREST-windows-x86_64.exe` | кросс-сборка mingw на Linux-раннере |
| macOS | `SendeREST-macos.dmg` | собирается вручную (см. docs/runners-setup.md, раздел 4.3) |

Настройка раннеров описана в [docs/runners-setup.md](docs/runners-setup.md).
macOS-джобы в CI нет (нет Mac-железа); при появлении Mac её код там же, в разделе 4.2.

Локальная кросс-сборка Windows (если установлен mingw-w64):

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
# результат: target/x86_64-pc-windows-gnu/release/SendeREST.exe
```

## Структура проекта

```
src/
├── main.rs         — точка входа (eframe)
├── curl_parser.rs  — парсер curl-команд + юнит-тесты
├── http_client.rs  — отправка запросов (reqwest), декодирование ответов
└── ui.rs           — интерфейс (egui): формы, вкладки, таблицы
```

## Примеры импорта curl

```bash
# Простой GET
curl https://api.example.com/users

# POST с JSON
curl -X POST https://api.example.com/users \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer my-token" \
  -d '{"name": "Ivan", "email": "ivan@example.com"}'

# Basic Auth и cookies
curl -u admin:s3cret -b "session=abc" https://api.example.com/dashboard
```

## Технологии

| Крейт | Назначение |
|---|---|
| `eframe` / `egui` | Графический интерфейс |
| `reqwest` | HTTP/HTTPS-клиент |
| `tokio` | Асинхронный рантайм |
| `serde` / `serde_json` | Работа с JSON |
| `encoding_rs` | Декодирование не-UTF-8 ответов |
| `arboard` | Буфер обмена (вставка curl) |

## Дорожная карта

- [ ] Сохранение коллекций запросов между сессиями
- [ ] Bearer-токены и другие типы авторизации
- [ ] Просмотр ответа в режимах Pretty / Raw / Preview
- [ ] Экспорт запроса обратно в curl (кнопка «</> Code», как в Postman)
- [ ] Тёмная тема

## Лицензия

MIT

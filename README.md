# SendeREST

Кроссплатформенный API-клиент с графическим интерфейсом на Rust — альтернатива Postman.
Принимает на вход команды `curl` в разных форматах, раскладывает их по параметрам,
заголовкам и телу запроса, умеет отправлять HTTP/HTTPS запросы и показывать ответ.

## Возможности

- **Интерфейс в стиле Postman** — вкладки запросов, модальное окно импорта curl,
  синий дизайн, шапка с кнопкой History.
- **Импорт curl** — при создании новой вкладки (кнопка «✚» или Ctrl+T) открывается
  модальное окно: вставьте команду curl (bash, cmd или PowerShell) и получите
  готовый редактируемый запрос — метод, URL, query-параметры, заголовки, тело,
  Basic Auth, cookies.
- **Конструктор запросов** — вкладки Params / Headers / Body / Auth с таблицами
  «ключ — значение — описание», как в Postman: добавляйте, удаляйте и временно
  отключайте строки. Описание (description) служит подсказкой и в запрос не отправляется.
- **Вкладки запросов** — работайте с несколькими запросами одновременно:
  каждая вкладка хранит свой запрос и ответ. Вкладки можно перетаскивать
  мышью, меняя порядок (он сохраняется вместе с сессией).
- **Все HTTP-методы** — GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS, TRACE, CONNECT,
  с цветовой индикацией метода.
- **Отправка запросов** — HTTP и HTTPS (в том числе с самоподписанными сертификатами),
  выполнение в фоновом потоке, интерфейс не подвисает.
- **Просмотр ответа** — статус с цветовой индикацией, время выполнения, размер,
  вкладки Body (с pretty-print JSON) и Headers, кнопка «📋 Copy» для копирования тела
  ответа в буфер обмена.
- **История запросов** — кнопка «🕓 History» в шапке открывает модальное окно
  со списком отправленных запросов (время, метод, URL, статус, длительность) и
  детальным просмотром с сохранённым ответом каждого запроса.
- **Кодировки** — поддержка ответов в windows-1251, koi8-r, utf-16 и других
  не-UTF-8 кодировках.
- **Рендеринг через wgpu** — Vulkan (Linux) / DirectX 12 (Windows 10/11) /
  Metal (macOS). Работает даже там, где нет OpenGL 2.0+ (RDP, старые драйверы).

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

Проект собирается двумя CI-системами: **GitHub Actions** (`.github/workflows/build.yml`)
и GitLab CI (`.gitlab-ci.yml`, self-hosted — см. [docs/runners-setup.md](docs/runners-setup.md)).

GitHub Actions запускается при push в `master`/`main`, при pull request и вручную
(вкладка **Actions → Build → Run workflow**):

| Платформа | Артефакт | Способ |
|---|---|---|
| Linux | `SendeREST-linux-x86_64` (бинарник), `sendrest-linux-amd64.deb`, `SendeREST-x86_64.AppImage` | нативная сборка на `ubuntu-latest` |
| Windows 10/11 | `SendeREST-windows-x86_64.exe` | нативная сборка на `windows-latest` |
| macOS | `SendeREST-macos.dmg` + `.app` | нативная сборка на `macos-latest` |

Артефакты GitHub скачиваются со страницы запуска: **Actions** → нужный run →
блок **Artifacts** внизу (хранятся 7 дней).

**Установка .deb на Debian/Ubuntu:**

```bash
cd ~/Downloads                      # каталог, куда скачан пакет
file sendrest-linux-amd64.deb       # должно быть: Debian binary package
sudo apt install ./sendrest-linux-amd64.deb
sendrest   # запуск
```

⚠️ Не запускайте .deb как `./sendrest-linux-amd64.deb` (и не выбирайте
«Запустить» в файловом менеджере) — это бинарный пакет (ar-архив), а не скрипт.
Именно поэтому bash отвечает `синтаксическая ошибка ... "newline" \`!<arch>'`:
`!<arch>` — первые байты любого .deb. Устанавливать нужно пакетным менеджером
(`apt install`/`dpkg -i`/двойной клик → «Открыть в менеджере пакетов»).

Если качали кнопкой «Download artifacts» в GitLab, приходит **zip-архив**
`sendrest-deb-<sha>.zip` — сначала распакуйте его, внутри лежит
`artifacts/deb/sendrest-linux-amd64.deb`. Проверка: `file *.deb` →
`Debian binary package`; если `Zip archive data` — файл ещё не распакован.
Пакет содержит бинарь для x86_64, зависимости: только libc + X11/Wayland/OpenGL
рантайм-библиотеки (есть на любом десктопе); WebKit/GTK не нужны.

**AppImage — запуск без установки (любой дистрибутив):**

```bash
chmod +x SendeREST-x86_64.AppImage
./SendeREST-x86_64.AppImage
```

Для запуска на системах без FUSE: `./SendeREST-x86_64.AppImage --appimage-extract`
и затем `squashfs-root/AppRun`. Требования те же: libc + X11/Wayland/OpenGL
рантайм-библиотеки.

Локальная кросс-сборка Windows (если установлен mingw-w64):

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
# результат: target/x86_64-pc-windows-gnu/release/SendeREST.exe
```

## Структура проекта

```
src/
├── main.rs         — точка входа (eframe), иконка окна
├── curl_parser.rs  — парсер curl-команд + юнит-тесты
├── http_client.rs  — отправка запросов (reqwest), декодирование ответов
└── ui.rs           — интерфейс (egui): формы, вкладки, таблицы
assets/             — иконки (PNG 16–256, .ico для Windows)
build.rs            — встраивание .ico в exe (только под Windows-таргет)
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
| `eframe` / `egui` | Графический интерфейс (рендеринг wgpu: Vulkan/DX12/Metal) |
| `reqwest` | HTTP/HTTPS-клиент (TLS через rustls, без OpenSSL) |
| `tokio` | Асинхронный рантайм |
| `serde` / `serde_json` | Работа с JSON |
| `encoding_rs` | Декодирование не-UTF-8 ответов |
| `arboard` | Буфер обмена (вставка curl), с Wayland-поддержкой |

## Устранение неполадок

| Проблема | Решение |
|---|---|
| Windows: `egui_glow requires opengl 2.0+` | Устранено: приложение использует wgpu (DX12). Обновите exe из свежего пайплайна. |
| `413 Request Entity Too Large` при загрузке артефактов в CI | Увеличьте `client_max_body_size` в nginx-прокси перед GitLab и в `gitlab.rb` (см. docs/runners-setup.md, раздел 8). |
| Джобы CI в статусе stuck | Тег джобы не совпадает с тегом раннера (сейчас `senderest`). См. docs/runners-setup.md. |
| Не устанавливается .deb: `синтаксическая ошибка рядом с неожиданным маркером "newline" \`!<arch>'\`` | Файл — валидный .deb, но его пытаются **исполнить** (двойной клик «Запустить», `./file.deb`, `bash file.deb`). `!<arch>` — сигнатура ar-архива, с которой начинается любой .deb. Ставьте через `sudo apt install ./file.deb` (или `sudo dpkg -i file.deb` + `sudo apt -f install`). |
| Скачанный из GitLab артефакт не открывается как .deb | Кнопка «Download artifacts» отдаёт **zip** (`sendrest-deb-<sha>.zip`). Распакуйте его (`unzip ...`) — внутри `artifacts/deb/sendrest-linux-amd64.deb`. |
| Не устанавливается .deb (общая проверка) | `file file.deb` должен показать `Debian binary package`; если `Zip archive data` — файл не распакован. Не исполняйте .deb напрямую. |

## Дорожная карта

- [ ] Сохранение коллекций запросов между сессиями
- [ ] Bearer-токены и другие типы авторизации
- [ ] Просмотр ответа в режимах Pretty / Raw / Preview
- [ ] Экспорт запроса обратно в curl (кнопка «</> Code», как в Postman)
- [ ] Тёмная тема

## Лицензия

MIT

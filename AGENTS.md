# AGENTS.md

Журнал работы над проектом SendeREST (API-клиент в духе Postman на Rust + egui).
Здесь фиксируются выполненные шаги и планы — для контекста между сессиями.

## Команды

- Сборка: `~/.cargo/bin/cargo build` (cargo не в PATH)
- Тесты: `~/.cargo/bin/cargo test`
- Запуск: `~/.cargo/bin/cargo run`

## Выполнено

### Сессия 1 — базовый функционал (2026-11-06)

- **Архитектура**: разбили код на модули вместо одного `main.rs`:
  - `src/curl_parser.rs` — парсер curl (bash/cmd/PowerShell): кавычки, экранирование,
    переносы `\`, флаги `-X/-H/-d/-u/-b/-A/-e/-F`, склеенные значения (`-XPUT`),
    `-G` (перенос `-d` в query), игнорирование неизвестных флагов.
  - `src/http_client.rs` — отправка запросов через reqwest в отдельном потоке
    (tokio current-thread runtime), таймаут 30 c, декодирование не-UTF-8 ответов
    (encoding_rs: windows-1251, koi8-r, utf-16 и др.).
  - `src/ui.rs` — интерфейс: выбор метода, URL, вкладки Params/Headers/Body/Auth,
    таблицы ключ-значение (добавление/удаление/отключение строк), Basic Auth,
    панель импорта curl с кнопкой «Вставить из буфера» (arboard), панель ответа
    (статус с цветом, время, размер, Body с pretty-print JSON, Headers).
- **Зависимости**: добавлены `encoding_rs = "0.8"` и `arboard = "3"`.
- **Тесты**: 15 юнит-тестов на парсер curl и утилиты UI — все проходят.

### Сессия 2 — исправление UI и документация (2026-11-06)

- **Баг: красные надписи "First Scroll Area" / "Second Scroll Area"** в интерфейсе.
  Причина: несколько `ScrollArea` без явного `id_salt` — egui назначает всем ID по
  умолчанию (`scroll_area`), совпадающие ID вызывают debug-предупреждение,
  которое egui рисует поверх виджетов.
  Исправление: каждому `ScrollArea` задан уникальный `id_salt`
  (`scroll_params`, `scroll_headers`, `scroll_curl_input`, `scroll_response_body`,
  `scroll_response_headers`); методу `KeyValueTable::show` добавлен параметр
  `table_id`, из него же строятся уникальные ID для `Grid`. Сборка и тесты — ок.
- **Документация**: создан `README.md` (возможности, сборка/запуск, структура,
  примеры curl, стек технологий, дорожная карта) и этот `AGENTS.md`.

### Сессия 3 — интерфейс в стиле Postman (2026-11-06)

Изучена документация Postman (navigating-postman, postman-elements, use-collections).
Реализовано по образцу интерфейса Postman:

- **Вкладки запросов (workbench tabs)** — несколько одновременных запросов, каждая
  вкладка — свой `RequestSession` (метод/URL/params/headers/body/auth/ответ).
  Название вкладки — домен из URL или «Untitled». Крестик закрывает вкладку,
  при закрытии последней открывается новая пустая. Горячая клавиша **Ctrl+T**.
- **Модальное окно импорта curl** — открывается при создании новой вкладки (кнопка «＋»
  или Ctrl+T). Использован встроенный `egui::Modal` (появился в egui 0.31): затемнение
  фона, закрытие по клику вне окна или Esc. Кнопки: «Вставить из буфера», «Очистить»,
  «Импортировать», «Пропустить (пустая вкладка)».
- **Сайдбар History** — список отправленных запросов (метод цветом по типу, URL, статус),
  до 50 записей; клик открывает запрос в новой вкладке. Кнопка «＋ New».
- **Таблица Params/Headers с колонкой Description** — key / value / description,
  как в Postman. Description — только для пользователя, в запрос не отправляется
  (покрыто тестом). Чекбокс включения строки и кнопка удаления сохранены.
- **Кнопка «⧉ Copy»** в панели ответа — копирует тело ответа в буфер обмена (arboard),
  с подтверждением «Скопировано ✓» в течение 2 секунд.
- **Оформление**: шапка с оранжевым логотипом (фирменный #FF6C37 Postman), цветные
  методы (GET зелёный, POST оранжевый, PUT синий, DELETE красный), статус ответа
  в одну строку с временем и размером, таблица ответа Key/Value.
- **Рефакторинг заимствований**: `spawn_send(session, &tx)` и `copy_to_clipboard(&str)`
  вынесены в свободные функции — иначе замыкания egui конфликтуют с `&mut self`
  при одновременном доступе к активной вкладке.
- **Тесты**: добавлены 4 (итого 19): название вкладки из URL, truncate, description
  не попадает в запрос, отключённые строки не отправляются.

### Сессия 4 — буфер обмена, синий дизайн, символы кнопок (2026-11-06)

- **Баг: «Вставить из буфера» не работает**. Причина: сессия Wayland, а arboard был
  собран только с X11-бэкендом (x11rb). Исправление:
  1) в `Cargo.toml` включена фича `wayland-data-control` (в дереве появился `wl-clipboard-rs`);
  2) добавлены fallback-пути через CLI-утилиты: копирование `wl-copy`/`xclip`/`xsel`,
     чтение `wl-paste`/`xclip -o`/`xsel -o` (функции `copy_to_clipboard`/`paste_from_clipboard`);
  3) если буфер недоступен — понятное сообщение об ошибке в модалке, а при копировании
     ответа — «Ошибка копирования ✗» вместо молчаливой неудачи.
- **Синий дизайн вместо оранжевого**: шапка тёмно-синяя `#193C6E` с голубым акцентом,
  акцентные кнопки (Send, Импортировать) — синие `#0078D7` (константа `SEND_BLUE`),
  белый текст на кнопках.
- **Символы на кнопках** (по запросу пользователя): ➤ Send, 📥 Импортировать,
  📋 Вставить из буфера / Copy, 🧹 Очистить, ⏭ Пропустить, ➕ Добавить строку,
  🗑 удалить строку, ✖ закрыть вкладку, 🗂️ ＋ New. Ко всем добавлены tooltip
  (`on_hover_text`) с пояснением.
- **Выравнивание строки запроса**: селектор метода (90 px), кнопка Send (96 px) и
  адресная строка (весь остаток ширины) — единой высоты 26 px.
- Тесты: 19 проходят, сборка без предупреждений.

### Сессия 5 — шрифты и высота строки запроса (2026-11-06)

- **Баг: символы на кнопках не отображались**. Диагностика: написан вспомогательный
  бинарник с ab_glyph (движок egui), который проверяет `glyph_id() != 0` для каждого
  символа в четырёх встроенных шрифтах (Ubuntu-Light, NotoEmoji-Regular,
  emoji-icon-font, Hack). Результат: часть эмодзи (🧹 ➤ ⏭ ✓ ✗ ✖ ⧉ ＋ ⇄) отсутствует
  во всех встроенных шрифтах, а проверка через cmap была ложноположительной.
  Исправление: все символы UI заменены на поддерживаемые:
  ▶ Send / Вставить, 📥 Импортировать, 📋 Copy, ❌ Очистить / закрыть вкладку,
  ⏩ Пропустить, ✚ Добавить / новая вкладка, 🗑 удалить строку, ▣ + New,
  ✔ «Скопировано». Проверка автоматизирована юнит-тестом
  `builtin_fonts_cover_button_symbols` (через `egui::epaint::text::Fonts::has_glyph`).
- **Баг: элементы строки запроса разной высоты**. Причина: `ComboBox::height()`
  задаёт высоту выпадающего меню, а не кнопки (проверено по исходникам egui 0.31,
  combo_box.rs); высота кнопки комбобокса определяется `spacing.interact_size.y`.
  Исправление: убрали `.height()` у ComboBox, вместо этого
  `ui.spacing_mut().interact_size.y = 26.0` перед строкой — теперь метод/Send/URL
  одной высоты 26 px.
- Тестов: 20 (добавлен шрифтовой). Сборка без предупреждений.

### Сессия 6 — ответ не был виден + история в модальном окне (2026-11-06)

- **Баг: после отправки запроса ответ не появлялся**. Сам запрос работал (проверено
  curl'ом и отдельным тестовым бинарником с копией логики http_client: jsonplaceholder
  отвечает 200 OK за ~150 мс). Причина в компоновке: таблица Params/Headers рендерилась
  в `ScrollArea` с `auto_shrink([false, false])` — он забирал всю высоту CentralPanel
  и выталкивал панель Response за нижнюю границу окна. Исправление: таблице задана
  фиксированная `max_height(150.0)` — Response всегда виден.
- **История перенесена из сайдбара в модальное окно** (по запросу пользователя):
  - Сайдбар History удалён полностью; в шапке справа кнопка «🕓 History».
  - Модалка (`egui::Modal`) со списком: Время (UTC) / Метод / URL / Статус / Время мс /
    удаление записи 🗑; клик по URL открывает детальный просмотр.
  - Детальный просмотр: метод, полный URL, время отправки (UTC), статус, время
    выполнения, размер, сворачиваемые блоки Body (pretty JSON) и Headers —
    **сохранённый ответ того самого запроса**.
  - Кнопки «◀ Назад к списку» и «🗑 Очистить всё»; закрытие по Esc/клику вне окна.
  - `HistoryEntry` теперь хранит `duration_ms`, `timestamp` и полный `ResponseInfo`.
- Тестов: 22 (добавлены: формат UTC-времени, сохранение ответа в записи истории;
  шрифтовой тест расширен символами 🕓 ◀).

### Сессия 7 — сборки под Linux/Windows/macOS + GitLab CI (2026-11-06)

- **Зависимости**: reqwest переведён с default (OpenSSL) на `rustls-tls`
  (`default-features = false`) — иначе кросс-сборка под Windows требует
  настройки OpenSSL, а нативные сборки — libssl-dev. Теперь сборки самодостаточны.
- **Профиль release**: добавлен `[profile.release]` с `opt-level = "z"`, `lto`,
  `codegen-units = 1`, `strip = true`, `panic = "abort"` — бинарник ужался
  с 20 МБ (debug) до 7.8 МБ (Linux) и 4.7 МБ (Windows exe).
- **Локально проверено**:
  - Linux x86_64 release — собран, GUI запускается (проверено через DISPLAY=:0);
  - Windows x86_64 кросс-сборкой mingw-w64 (`x86_64-pc-windows-gnu`) — exe 4.7 МБ,
    `file` подтверждает PE32+; rustup-таргет добавлен;
  - тесты: 22 проходят на rustls-зависимостях.
- **`.gitlab-ci.yml`** (self-hosted GitLab, раннеров пока нет):
  - stages: test → build → package;
  - `test:linux` — cargo test на rust:1.85;
  - `build:linux` — release-бинарник в artifacts;
  - `package:deb` — сборка .deb (control + desktop-файл, dpkg-deb);
  - `build:windows` — кросс-сборка на Linux-раннере (apt install mingw-w64,
    rustup target add x86_64-pc-windows-gnu), отдельный CARGO_TARGET_DIR для кэша;
  - `build:macos` — нативная сборка .app + .dmg (hdiutil), `allow_failure: true`
    и тег `macos`: пайплайн зелёный, пока macOS-раннера нет;
  - cache для .cargo и target на каждую платформу.
- **`docs/runners-setup.md`** — пошаговая инструкция настройки раннеров:
  Docker executor на Linux (обязателен), Windows shell (опционален — кросс-сборка
  покрывает), macOS shell (опционален), shell executor без Docker, получение
  токена регистрации, проверка, таблица частых проблем (stuck jobs из-за тегов и пр.).
- `.gitignore` дополнен (`/target-windows`, `/.cargo`, `/artifacts`, `/pkg`).
- Пользователь: Docker на CachyOS не установлен — даны команды установки
  (pacman -S docker docker-compose, systemctl enable --now, usermod -aG docker).

### Сессия 8 — проверка CI локально в Docker (2026-11-06)

- Пользователь установил Docker на CachyOS — прогнали все CI-джобы локально
  в тех же образах, что указаны в `.gitlab-ci.yml`.
- **Баг: образ `rust:1.85` не собирает проект** — зависимости `image@0.25.10`
  (через arboard) и `wayland-protocols@0.32.13` требуют rustc ≥ 1.88.
  Исправление: образ обновлён на `rust:1.99` (актуальный stable на 2026-11)
  в `.gitlab-ci.yml` и docs/runners-setup.md.
- **Проверено в контейнерах `rust:1.99`** (volume для cargo-кэша, как в CI):
  - `cargo test --release` — 22/22 проходят;
  - `cargo build --release` — 7.8 МБ бинарник;
  - сборка `.deb` (dpkg-deb) — пакет 3.0 МБ, `dpkg-deb --info` валиден;
  - кросс-сборка Windows (mingw-w64 + x86_64-pc-windows-gnu) — exe 4.7 МБ, PE32+.
- Docker-контейнеры создают root-owned файлы в volume — очистка артефактов
  (`pkg/`, `target-windows/`) выполнялась через контейнер.
- `.gitignore` покрывает `target-windows/`, `artifacts/`, `pkg/` — протестировано
  `git check-ignore`.
- Документация: README обновлён (rust:1.99), runners-setup — образы раннеров.

### Сессия 8.1 — настройка раннера и правка macOS-джобы (2026-11-06)

- **Раннер подключён и работает** (self-hosted GitLab `https://server-kost.ru:8106`,
  проект `dev-utils/senderest`):
  - контейнер `gitlab-runner` (образ `gitlab/gitlab-runner:latest`, 19.5.3),
    volume `gitlab-runner-config`, docker-socket проброшен;
  - регистрация: в новых GitLab (16+) теги задаются на сервере при создании раннера —
    в `register` передаются только `--url`, `--token`, `--executor docker`,
    `--docker-image rust:1.99`; `--tag-list` при auth-токене запрещён (FATAL);
  - `concurrent = 4` (было 1 — рекомендация из лога про request bottleneck);
  - stuck-джоба `test:linux` подхватилась сразу.
- **Баг: `build:macos` висел stuck** — `allow_failure: true` не мешает джобе ждать
  раннер, тег `macos` не совпадал ни с одним раннером. Исправление: `when: manual`
  — джоба запускается только вручную кнопкой в GitLab, когда появится macOS-раннер;
  `allow_failure: true` сохранён (упадёт — пайплайн останется зелёным).

### Сессия 8.2 — удаление macOS-джобы из CI (2026-11-06)

- **Решение по macOS**: Mac-железа нет и не предвидится — джоба `build:macos`
  удалена из `.gitlab-ci.yml` полностью (ранее была `when: manual`, но висела
  в stuck и шумела в UI). Пайплайн теперь: test:linux → build:linux +
  build:windows → package:deb.
- Код джобы сохранён в `docs/runners-setup.md` (раздел 5.2) — при появлении Mac
  блок возвращается в CI после регистрации раннера с тегом `macos`.
- Там же (5.3) — инструкция ручной сборки .app/.dmg на любом Mac за 5 минут
  (git clone → cargo build → Info.plist → hdiutil), для разовых сборок.
- Документация runners-setup приведена к фактическому состоянию: исправлены
  команды регистрации (без `--tag-list` — запрещён с auth-токеном), URL GitLab
  (`https://server-kost.ru:8106/`), раздел «Частые проблемы» дополнен реально
  встретившимися ошибками: stuck-джобы, reserved config при регистрации,
  **413 Request Entity Too Large** (лимит nginx client_max_body_size — чинится
  на реверс-прокси и в gitlab.rb), MSRV rustc 1.88.

### Сессия 9 — фикс ошибки OpenGL на Windows (2026-11-06)

- **Баг на Windows 10**: `OpenGL(PainterError("egui_glow requires opengl 2.0+."))`
  при запуске. Причина: eframe по умолчанию использует рендерер glow (OpenGL),
  а на многих Windows 10 (старые драйверы Intel, RDP-сессии, виртуалки)
  доступен только OpenGL 1.1 без нормального ICD-драйвера.
- **Исправление**: перевод рендеринга на wgpu (Vulkan/DX12/Metal):
  - `Cargo.toml`: у eframe включена фича `wgpu`;
  - `src/main.rs`: `renderer: Renderer::Wgpu` + `WgpuConfiguration` с
    `backends: wgpu::Backends::PRIMARY` (Vulkan + Metal + DX12; GL исключён —
    тот же старый OpenGL, что ломал glow). На Windows 10 берётся DX12
    (есть всегда), на Linux — Vulkan, на macOS — Metal.
  - Доступ к типам: `eframe::egui_wgpu` (реэкспорт), `egui_wgpu::wgpu` —
    отдельные крейты в Cargo.toml подключать не нужно.
- **Проверено**: GUI запускается на Wayland/AMD (wgpu + Vulkan); 22 теста;
  кросс-сборка Windows exe с wgpu — 6.4 МБ.
- Коммит «Рендеринг: wgpu...» — после push в CI пересобрать артефакты (Retry).

### Сессия 10 — фикс зависимостей .deb (2026-11-07)

- **Пользовательская ошибка при установке .deb**: «синтаксическая ошибка рядом с
  неожиданным маркером newline, строка 1: '!<arch>'» — бинарный .deb запускали
  как скрипт (`./file.deb`), а не ставили через `apt install ./file.deb` или
  `dpkg -i`. `!<arch>` — это сигнатура ar-архива, с которой начинается deb.
- **Реальный баг в пакете**: в Depends были указаны libwebkit2gtk/libgtk-3,
  которые SendeREST не использует (egui рисует напрямую). На системах без webkit
  пакет не устанавливался бы. Проверка `readelf -d` показала: бинарник статически
  линкует только libc/libm/libgcc; все X11/Wayland/OpenGL библиотеки
  (libX11, libxkbcommon, libwayland-client, libEGL, libGL, libxcb и др.)
  подгружаются в рантайме через dlopen (strings подтверждает).
- **Исправлено**: Depends теперь список реальных рантайм-зависимостей
  (libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libxcb1, libx11-6,
  libxcursor1, libxrandr2, libxi6, libegl1, libgl1, libxrender1, libx11-xcb1),
  wl-clipboard/xclip в Suggests (для буфера обмена), Vulkan-ICD в Suggests.

### Сессия 10.1 — дубль поля Suggests в .deb control (2026-11-07)

- **CI упал на `package:deb`**: `dpkg-deb: error: parsing file 'pkg/DEBIAN/control'
  near line 8 package 'sendrest': duplicate value for 'Suggests' field`.
  Причина: в прошлой правке новая строка `Suggests: ... vulkan-icd | mesa-vulkan-drivers`
  была добавлена, а старая `Suggests: wl-clipboard | xclip | xsel` не удалена —
  в control оказалось два поля Suggests, dpkg-deb это запрещает.
- Исправление: оставлена одна строка
  `Suggests: wl-clipboard | xclip | xsel, mesa-vulkan-drivers`
  (заодно убран несуществующий пакет `vulkan-icd` — в Debian пакет называется
  `mesa-vulkan-drivers`).
- Проверено локально в rust:1.99: пакет собирается, `dpkg-deb --info` показывает
  ровно один Depends и один Suggests. Также из лога CI видно: серверный раннер
  `server-docker` работает (i3-10105), артефакты между джобами передаются
  (Downloading artifacts... ok — 413 починен).

### Сессия 11 — актуализация документации (2026-11-07)

Синхронизированы все три документа с фактическим состоянием проекта:

- **README.md**:
  - возможности обновлены: модальное окно History (вместо сайдбара), кнопки с
    символами (✚ ▶ 📋 ❌ ⏩), рендеринг wgpu (Vulkan/DX12/Metal);
  - стек: eframe с wgpu-фичей, reqwest на rustls, arboard с Wayland;
  - добавлен раздел «Устранение неполадок» (OpenGL-ошибка — устранена wgpu,
    413 в CI, stuck-джобы, установка .deb);
  - инструкция по установке .deb (`apt install ./file.deb`, предупреждение
    про исполнение deb как скрипта и про zip-обёртку артефактов GitLab);
  - срок хранения артефактов (1 неделя) и где их скачивать.
- **docs/runners-setup.md**:
  - шапка: таблица текущих раннеров (`linux-docker` на ПК Ryzen, `server-docker`
    на сервере i3-10105 — оба Docker/rust:1.99, тег `senderest`);
  - новый раздел 3 «Дополнительный Linux-раннер на сервере (Debian/Ubuntu)»:
    установка Docker, регистрация, concurrent=4, нюанс резолвинга домена;
  - нумерация разделов сдвинута (macOS — 5, частые проблемы — 8), ссылки
    в README/AGENTS обновлены на 5.2/5.3/8;
  - в частных проблемах: MSRV rustc 1.88, дубли полей в deb-control.

### Сессия 12 — диагностика «Ошибка сети»: полный error-chain (2026-11-07)

- **Симптом**: на Debian (Kubuntu 26.04) и Windows приложение при любых запросах
  (и http://, и https://) пишет «Ошибка сети»; на CachyOS работает. Сборки из CI
  (release, rust:1.99), локальная release-сборка и тест в том же контейнере на
  dev-машине — работают.
- **Найденный баг диагностики** (главная причина невозможности разобраться):
  `Display` у reqwest 0.12 печатает только «error sending request for url (…)»,
  а `Display` у `hyper_util::ConnectError` — только «dns error» /
  «connection error». Реальная причина (ошибка ОС: «Connection refused»,
  «Network is unreachable», «Temporary failure in name resolution» и т.д.)
  доступна только через цепочку `Error::source()`, которую код терял. В UI все
  сетевые ошибки выглядели одинаково бессодержательно — на любой машине.
- **Исправления** (src/http_client.rs):
  1) функция `error_chain()` — разворачивает цепочку source() в строку
     «reqwest: hyper: причина ОС»; теперь в панели ответа видна настоящая причина;
  2) полная цепочка дублируется в stderr (eprintln) — можно запускать из терминала
     и читать лог;
  3) добавлен `.connect_timeout(10s)` — недоступный хост не держит все 30 с.
- **Тесты**: +2 на error_chain (трёхуровневая цепочка, одиночная ошибка) —
  итого 24 (+1 #[ignore] сетевой smoke-тест `release_real_https_request`,
  запускается `cargo test --release -- --ignored`, работает и в rust:1.99).
- **Что это даёт**: при следующем воспроизведении «Ошибка сети» в UI будет
  видна корневая причина (например, «dns error: Temporary failure in name
  resolution» или «connect error: Connection refused (os error 111)») — по ней
  сразу станет ясно, проблема ли в DNS, файрволе, IPv6 или TLS.
- Если причина окажется в DNS на целевых машинах — рассмотреть фичу
  `hickory-dns` у reqwest (системный резолвер через getaddrinfo может
  отличаться между дистрибутивами).

## Известные особенности

- В egui 0.31 нет `egui::TabArea` — вкладки сделаны через `selectable_label`.
- eframe 0.31 требует `Ok(Box::new(app))` из конструктора (Result).
- Тело запроса отправляется, только если включён чекбокс «Отправлять тело запроса».
- Буфер обмена: сессия Wayland требует фичи `wayland-data-control` у arboard;
  fallback — утилиты `wl-clipboard` / `xclip` (в системе их нет, так что основной
  путь — arboard).
- Встроенные шрифты egui содержат НЕ все эмодзи: перед использованием символа в UI
  проверяйте его наличие (см. тест `builtin_fonts_cover_button_symbols` в ui.rs
  и вспомогательный подход с ab_glyph). Поддерживаются: ▶ 📥 📋 🗑 ⏩ ✚ ❌ ▣ ✔ ⚠
  и др.; НЕ поддерживаются: 🧹 ➤ ⏭ ✓ ✗ ✖ ⧉ ＋ ⇄.
- Высота кнопки ComboBox в egui управляется `spacing.interact_size.y`;
  метод `ComboBox::height()` задаёт только высоту выпадающего списка.
- `ScrollArea` с `auto_shrink([false, false])` внутри CentralPanel забирает всю
  доступную высоту и выталкивает следующий контент за экран — для таблиц
  в компоновке «запрос + ответ» использовать `max_height(...)`.
- Сборки: TLS через rustls (не OpenSSL) — требование кросс-компиляции Windows;
  не менять `default-features = false` у reqwest.
- Рендеринг: wgpu с `Backends::PRIMARY` (Vulkan/Metal/DX12). НЕ возвращаться
  на glow/OpenGL — на многих Windows 10 нет OpenGL 2.0+ (см. сессию 9).
  Типы wgpu брать из `eframe::egui_wgpu::wgpu`, не добавляя отдельные крейты.
- Linux-бинарник линкуется только libc/libm/libgcc; все X11/Wayland/GL-библиотеки
  грузятся через dlopen в рантайме. Depends в .deb = этот dlopen-список
  (см. .gitlab-ci.yml, package:deb). Не возвращать libwebkit2gtk/libgtk-3 —
  они не используются.
- В deb-control каждое поле указывается ОДИН раз; dpkg-deb падает с
  «duplicate value for ... field» при дублировании. Пакет `vulkan-icd` в Debian
  не существует — реальное имя `mesa-vulkan-drivers`.
- В reqwest/hyper `Display` ошибок НЕ включает корневую причину — она в цепочке
  `Error::source()`. Для сообщений пользователю использовать `error_chain()`
  (src/http_client.rs), иначе все сетевые ошибки выглядят как «error sending
  request» без деталей.
- В CI Windows собирается кросс-компиляцией на Linux-раннере (mingw-w64),
  отдельный Windows-раннер не нужен; macOS-джоба опциональна (allow_failure).
- Минимальный rustc для сборки — 1.88 (требуют image/wayland-protocols);
  в CI используется образ `rust:1.99`. При обновлении зависимостей проверяйте
  MSRV — Cargo.lock фиксирует версии, но toolchain в CI может отстать.
- Docker-контейнеры пишут файлы в volume от root — очистку сгенерированных
  артефактов делать через контейнер (`docker run --rm -v "$PWD":/project ... rm`), не руками.

## Будущие шаги

- [x] ~~Первый push в GitLab и прогон CI~~ — CI-джобы предварительно проверены
      локально в Docker (rust:1.99): тесты, Linux-сборка, .deb, Windows-кросс-сборка.
- [x] ~~Зарегистрировать раннер~~ — Docker-раннер `linux-docker` подключён
      (https://server-kost.ru:8106, concurrent=4), `test:linux` подхвачен.
- [ ] macOS-сборка: джоба удалена из CI (нет Mac); при появлении Mac — вернуть
      из docs/runners-setup.md (раздел 5.2) + раннер с тегом `macos`.
- [ ] Артефакты: иконка приложения (сейчас desktop-файл без icon-файла).
- [ ] Windows: подпись exe (signtool) при необходимости.
- [ ] macOS: кодовая подпись и нотаризация (codesign, notarytool) для распространения.
- [ ] AppImage для Linux как альтернатива .deb.
- [ ] Сохранение коллекций запросов между сессиями (serde + файл в config dir) —
      вкладки пока живут только в памяти.
- [ ] История: кнопка «Clear all», фильтр по строке, сохранение ответов (как Save Responses в Postman).
- [ ] Bearer-токены и OAuth2 в дополнение к Basic Auth (тип авторизации — селектор, как в Postman).
- [ ] Режимы просмотра ответа: Pretty / Raw / Preview (для HTML/изображений).
- [ ] Экспорт текущего запроса обратно в команду curl (кнопка «</> Code», как в Postman).
- [ ] Переключатель «проверять TLS-сертификаты» (сейчас `danger_accept_invalid_certs(true)` —
      удобно для тестовых стендов, но небезопасно).
- [ ] Тёмная тема и настройки шрифта.
- [ ] Интеграционные тесты HTTP-клиента (например, через wiremock).
- [ ] Переименование вкладок двойным кликом; индикатор несохранённых изменений (точка на вкладке).

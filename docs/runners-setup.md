# Настройка GitLab-раннеров для SendeREST

В этом документе — пошаговая настройка раннеров для CI-пайплайна проекта
и реальные проблемы, с которыми мы столкнулись при настройке.

**Текущая конфигурация (актуально на 2026-11):**

| Раннер | Машина | Тег | Статус |
|---|---|---|---|
| `linux-docker` | локальный ПК (AMD Ryzen 7 5700X, CachyOS) | `senderest` | работает |
| `server-docker` | сервер server-kost.ru (Intel i3-10105, Debian) | `senderest` | работает |

Оба раннера — Docker executor с образом `rust:1.99`. Пайплайн берёт любой
свободный раннер с тегом `senderest`.

| Джоба | Раннер | Обязателен? |
|---|---|---|
| `test:linux`, `build:linux`, `package:deb` | Docker + Linux, тег `senderest` | Да |
| `build:windows` | Docker + Linux (кросс-сборка mingw) | Да |
| ~~`build:macos`~~ | macOS (shell) | удалена из CI — нет Mac (код в разделе 5.2) |

**Важно:** отдельный Windows-раннер не нужен — Windows-сборка делается
кросс-компиляцией на Linux-раннере.

---

## 1. Получение токена регистрации

В GitLab: ваш проект → **Settings → CI/CD → Runners → Expand**.

1. Выберите **New project runner**.
2. Отметьте ОС: **Linux**.
3. Заполните теги: **`senderest`** — должен совпадать с тегами джоб
   в `.gitlab-ci.yml`.
4. Нажмите **Create runner** — GitLab покажет токен
   вида `glrt-XXXXXXXXXXXXXXXXXXXX`.

> В GitLab 16+ токен показывается сразу при создании раннера; отдельная команда
> `gitlab-runner register` с interactive-вводом не требуется — GitLab даёт
> готовую однострочную команду `docker run ... register`.
>
> ⚠️ Токен показывается один раз. Не сохранили — удалите раннер и создайте новый.

---

## 2. Linux-раннер (Docker executor) — обязателен

Понадобится машина (та же, где GitLab, или любая другая) с Docker.

### 2.1. Запуск gitlab-runner в Docker

```bash
docker run -d --name gitlab-runner --restart always \
  -v gitlab-runner-config:/etc/gitlab-runner \
  -v /var/run/docker.sock:/var/run/docker.sock \
  gitlab/gitlab-runner:latest
```

### 2.2. Регистрация

Вставьте команду из GitLab (Settings → CI/CD → Runners), она выглядит так:

```bash
docker run --rm -it -v gitlab-runner-config:/etc/gitlab-runner \
  gitlab/gitlab-runner:latest register \
  --non-interactive \
  --url "https://ваш-gitlab.example.com/" \
  --token "glrt-XXXXXXXX" \
  --executor docker \
  --docker-image "rust:1.99" \
  --description "linux-docker-runner"
```

Затем в **Settings → CI/CD → Runners** убедитесь, что у раннера включён тег `senderest`
(теги задаются на сервере при создании раннера; `--tag-list` при регистрации
с auth-токеном `glrt-...` запрещён — GitLab вернёт ошибку
`Runner configuration ... is reserved`).

### 2.3. Проверка

На машине с раннером:

```bash
docker run --rm rust:1.99 cargo --version
```

Если команда вывела версию cargo — раннер готов к сборке.

### 2.4. Кэширование

Пайплайн использует cache (папки `.cargo/` и `target/`). Убедитесь, что в
`/etc/gitlab-runner/config.toml` на томе `gitlab-runner-config` для Docker-Executor
включён volume для кэша:

```toml
[[runners]]
  executor = "docker"
  [runners.docker]
    image = "rust:1.99"
    volumes = ["/cache"]
```

Это значение по умолчанию — обычно ничего дополнительно делать не нужно.

---

## 3. Дополнительный Linux-раннер на сервере (Debian/Ubuntu)

Второй раннер (например, на сервере, где стоит GitLab) даёт сборки 24/7,
независимо от локального ПК. Тот же Docker executor.

### 3.1. Установите Docker на сервере

```bash
curl -fsSL https://get.docker.com | sudo sh
sudo systemctl enable --now docker
docker --version
```

### 3.2. Создайте раннер в GitLab и зарегистрируйте

Новый токен (Settings → CI/CD → Runners → New project runner, тег `senderest`),
затем на сервере:

```bash
docker run -d --name gitlab-runner --restart always \
  -v gitlab-runner-config:/etc/gitlab-runner \
  -v /var/run/docker.sock:/var/run/docker.sock \
  gitlab/gitlab-runner:latest

docker run --rm -v gitlab-runner-config:/etc/gitlab-runner \
  gitlab/gitlab-runner:latest register --non-interactive \
  --url "https://server-kost.ru:8106" \
  --token "glrt-НОВЫЙ-ТОКЕН" \
  --executor docker \
  --docker-image "rust:1.99" \
  --docker-volumes /cache \
  --description "server-docker"

# Поднять параллелизм (по рекомендации из лога runner'а)
docker exec gitlab-runner sh -c \
  "sed -i 's/concurrent = 1/concurrent = 4/' /etc/gitlab-runner/config.toml"
docker restart gitlab-runner
```

Проверка: `docker exec gitlab-runner gitlab-runner verify` → is valid,
`docker logs gitlab-runner --tail 5` → «Checking for jobs...».

> Если GitLab и раннер на одном хосте и домен не резолвится из контейнера —
> используйте IP сервера в `--url`.

Оба раннера (локальный и серверный) с тегом `senderest` работают параллельно;
GitLab сам распределяет джобы. Первый прогон на новом раннере долгий (~5–7 мин,
скачивание зависимостей), далее кэш.

---

## 4. Windows-раннер (не обязателен)

Windows-сборка выполняется кросс-компиляцией на Linux-раннере, поэтому
Windows-раннер **не требуется**. Но если хотите нативную сборку на Windows-машине:

### 3.1. Установка gitlab-runner

Скачайте с https://docs.gitlab.com/runner/install/windows/ → `gitlab-runner.exe`
в `C:\GitLabRunner`.

### 3.2. Установка как службы (PowerShell от администратора)

```powershell
cd C:\GitLabRunner
.\gitlab-runner.exe install --working-directory C:\GitLabRunner
.\gitlab-runner.exe start
```

### 3.3. Регистрация

```powershell
.\gitlab-runner.exe register `
  --url "https://server-kost.ru:8106/" `
  --token "glrt-XXXXXXXX" `
  --executor shell `
  --shell powershell
```

Тег `windows` включается на сервере при создании раннера.

На машине должен быть установлен Rust (rustup) и VS Build Tools / MSVC.

> Если появится Windows-раннер с тегом `windows`, можно будет добавить в
> `.gitlab-ci.yml` нативную джобу `build:windows-native` (сборка MSVC-таргета).

---

## 5. macOS-раннер

> **Актуальное состояние (2026-11):** macOS-джоба удалена из пайплайна —
> Mac-железа нет. Ниже — что сделать, когда Mac появится.

### 5.1. Когда появится Mac: установка раннера

```bash
brew install gitlab-runner
brew services start gitlab-runner
```

Регистрация (создайте раннер в GitLab: Settings → CI/CD → Runners →
New project runner, тег `macos`; теги задаются на сервере, в команде
регистрации их указывать не нужно):

```bash
gitlab-runner register \
  --url "https://server-kost.ru:8106/" \
  --token "glrt-XXXXXXXX" \
  --executor shell
```

Требования на Mac:

- Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
- Xcode Command Line Tools: `xcode-select --install`
- Проверить: `cargo --version && hdiutil help` (для создания .dmg)

### 5.2. Вернуть джобу в пайплайн

Джоба удалена из `.gitlab-ci.yml` — её код сохранён ниже. После подключения
раннера с тегом `macos` добавьте этот блок обратно (после `build:windows`):

```yaml
build:macos:
  stage: build
  tags: [macos]
  cache:
    key: cargo-macos
    paths:
      - .cargo/
      - target/
  script:
    - cargo build --release
    - |
      APP="artifacts/macos/SendeREST.app/Contents/MacOS"
      mkdir -p "$APP" artifacts/macos/SendeREST.app/Contents/Resources
      cp target/release/SendeREST "$APP/SendeREST"
      chmod +x "$APP/SendeREST"
    - |
      cat > artifacts/macos/SendeREST.app/Contents/Info.plist <<EOF
      <?xml version="1.0" encoding="UTF-8"?>
      <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
      <plist version="1.0">
      <dict>
        <key>CFBundleName</key><string>SendeREST</string>
        <key>CFBundleIdentifier</key><string>com.sendrest.app</string>
        <key>CFBundleVersion</key><string>${PACKAGE_VERSION:-0.1.0}</string>
        <key>CFBundleShortVersionString</key><string>${PACKAGE_VERSION:-0.1.0}</string>
        <key>CFBundleExecutable</key><string>SendeREST</string>
        <key>CFBundlePackageType</key><string>APPL</string>
        <key>LSMinimumSystemVersion</key><string>10.13</string>
      </dict>
      </plist>
      EOF
    - mkdir -p artifacts/dmg
    - hdiutil create -volname SendeREST -srcfolder artifacts/macos/SendeREST.app -ov -format UDZO artifacts/dmg/SendeREST-macos.dmg
  artifacts:
    name: "sendrest-macos-$CI_COMMIT_SHORT_SHA"
    paths:
      - artifacts/
    expire_in: 1 week
```

### 5.3. Ручная сборка .dmg без раннера (на любом Mac за 5 минут)

Если разово нужен dmg (собрать у друга/на работе/в аренду на час):

```bash
# 1. Установить Rust, если нет
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# 2. Забрать код
git clone https://server-kost.ru:8106/dev-utils/senderest.git
cd senderest

# 3. Собрать
cargo build --release

# 4. Собрать .app bundle
APP=SendeREST.app/Contents/MacOS
mkdir -p "$APP" SendeREST.app/Contents/Resources
cp target/release/SendeREST "$APP/SendeREST" && chmod +x "$APP/SendeREST"
cat > SendeREST.app/Contents/Info.plist <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>SendeREST</string>
  <key>CFBundleIdentifier</key><string>com.sendrest.app</string>
  <key>CFBundleVersion</key><string>0.1.0</string>
  <key>CFBundleExecutable</key><string>SendeREST</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>10.13</string>
</dict>
</plist>
EOF

# 5. Упаковать в dmg
hdiutil create -volname SendeREST -srcfolder SendeREST.app -ov -format UDZO SendeREST-macos.dmg
```

Готовый `SendeREST-macos.dmg` заберите с Mac (AirDrop/флешка/облако) и
распространяйте. Без подписи (codesign) при первом запуске пользователю
нужно ПКМ → Open — это нормально для не-MAS-приложений.

> **Примечание:** macOS легально запускать только на железе Apple.
> Вариант «macOS VM на Linux-сервере» (OSX-KVM/Docker-OSX) технически возможен,
> но нарушает EULA Apple и не рекомендуется.

---

## 6. Альтернатива: Linux-раннер без Docker (shell executor)

Если Docker на машине-раннере использовать нельзя:

```bash
# Установка через пакетный менеджер
curl -L "https://packages.gitlab.com/install/repositories/runner/gitlab-runner/script.deb.sh" | sudo bash
sudo apt install gitlab-runner   # Debian/Ubuntu
# или
sudo dnf install gitlab-runner   # Fedora/RHEL

sudo gitlab-runner register \
  --url "https://server-kost.ru:8106/" \
  --token "glrt-XXXXXXXX" \
  --executor shell

sudo usermod -aG docker gitlab-runner  # если нужен docker внутри джоб
```

На машине должен быть установлен Rust:
`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
и `mingw-w64` для Windows-джобы:
`sudo apt install mingw-w64` (или эквивалент для вашего дистрибутива).

---

## 7. Проверка пайплайна

После регистрации раннеров:

1. Сделайте push в GitLab (`git remote add origin <URL>`, `git push -u origin master`).
2. Откройте **Build → Pipelines** — должен запуститься пайплайн:
   - `test:linux` → `build:linux` → `package:deb` (зелёные)
   - `build:windows` (зелёный, кросс-сборка)
3. Артефакты появятся в разделе **Pipelines → <пайплайн> → Job artifacts**:
   - `artifacts/linux/SendeREST-linux-x86_64`
   - `artifacts/deb/sendrest-linux-amd64.deb`
   - `artifacts/windows/SendeREST-windows-x86_64.exe`
   - `SendeREST-macos.dmg` — собирается вручную (см. раздел 5.3), в CI нет

---

## 8. Частые проблемы (реально встретившиеся)

| Проблема | Решение |
|---|---|
| Джоба висит в *pending* (stuck), «no runners that match tags» | Теги джобы не совпадают с тегами раннера. Создайте раннер с нужным тегом в Settings → CI/CD → Runners. Так было с `test:linux` до подключения раннера. |
| `FATAL: Runner configuration ... is reserved ... cannot be specified when registering with a runner authentication token` | В GitLab 16+ `--tag-list`, `--paused`, `--run-untagged` и пр. задаются на сервере при создании раннера, а не в команде `register`. Регистрируйте только с `--url`, `--token`, `--executor`, `--docker-image`. |
| `413 Request Entity Too Large` при загрузке артефактов | Лимит nginx на загрузку (по умолчанию 1 МБ). В реверс-прокси и в GitLab: `client_max_body_size 250m;` (реверс) и `nginx['client_max_body_size'] = '250m'` в `gitlab.rb`/`GITLAB_OMNIBUS_CONFIG` + reconfigure/reload. После правки — Retry джоб. |
| `image@0.25.10 requires rustc 1.88` | Старый образ rust в CI. Обновите образ в `.gitlab-ci.yml` (используем `rust:1.99`). |
| `docker: command not found` в джобе | Раннер зарегистрирован как `shell`, а не `docker`. Перерегистрируйте с `--executor docker`. |
| Медленные сборки | Проверьте, что cache работает (в логе джобы секция «Restoring cache» → «Successfully extracted cache»). Первая сборка долгая (~5 мин), следующие ~1 мин. |
| Windows: linker не найден | В кросс-сборке используется mingw (`x86_64-w64-mingw32-gcc`). Устанавливается в `before_script` джобы автоматически. |

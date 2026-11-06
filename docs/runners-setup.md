# Настройка GitLab-раннеров для SendeREST

В этом документе — пошаговая настройка раннеров для CI-пайплайна проекта.
Пайплайн (`.gitlab-ci.yml`) рассчитан на такую конфигурацию:

| Джоба | Раннер | Обязателен? |
|---|---|---|
| `test:linux`, `build:linux`, `package:deb` | Linux + Docker | Да |
| `build:windows` | Linux + Docker (кросс-сборка mingw) | Да |
| `build:macos` | macOS (shell) | Нет — `allow_failure: true` |

**Важно:** отдельный Windows-раннер не нужен — Windows-сборка делается
кросс-компиляцией на Linux-раннере. macOS-джоба помечена опциональной:
пайплайн будет зелёным даже без macOS-раннера.

---

## 1. Получение токена регистрации

В GitLab: ваш проект → **Settings → CI/CD → Runners → Expand**.

1. Выберите **New project runner**.
2. Отметьте ОС: **Linux** (и, при наличии машины, **macOS**).
3. Заполните теги: `linux` (или `macos`) — они должны совпадать с тегами джоб.
4. Нажмите **Create runner** — GitLab покажет команду регистрации с токеном
   вида `glrt-XXXXXXXXXXXXXXXXXXXX`.

> В GitLab 16+ токен показывается сразу при создании раннера; отдельная команда
> `gitlab-runner register` с interactive-вводом не требуется — GitLab даёт
> готовую однострочную команду `docker run ... register`.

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

Затем в **Settings → CI/CD → Runners** у раннера включите тег `linux`
(или укажите его при регистрации: `--tag-list "linux"`).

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

## 3. Windows-раннер (не обязателен)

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
  --url "https://ваш-gitlab.example.com/" `
  --token "glrt-XXXXXXXX" `
  --executor shell `
  --shell powershell `
  --tag-list "windows"
```

На машине должен быть установлен Rust (rustup) и VS Build Tools / MSVC.

> Если появится Windows-раннер с тегом `windows`, можно будет добавить в
> `.gitlab-ci.yml` нативную джобу `build:windows-native` (сборка MSVC-таргета).

---

## 4. macOS-раннер (опционально)

Нужна машина Mac. Джоба `build:macos` помечена `allow_failure: true`, поэтому
без неё всё будет работать.

### 4.1. Установка

```bash
brew install gitlab-runner
brew services start gitlab-runner
```

### 4.2. Регистрация

```bash
gitlab-runner register \
  --url "https://ваш-gitlab.example.com/" \
  --token "glrt-XXXXXXXX" \
  --executor shell \
  --tag-list "macos"
```

### 4.3. Требования на Mac

- Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
- Xcode Command Line Tools: `xcode-select --install`
- Проверить: `cargo --version && hdiutil help` (для создания .dmg)

---

## 5. Альтернатива: Linux-раннер без Docker (shell executor)

Если Docker на машине-раннере использовать нельзя:

```bash
# Установка через пакетный менеджер
curl -L "https://packages.gitlab.com/install/repositories/runner/gitlab-runner/script.deb.sh" | sudo bash
sudo apt install gitlab-runner   # Debian/Ubuntu
# или
sudo dnf install gitlab-runner   # Fedora/RHEL

sudo gitlab-runner register \
  --url "https://ваш-gitlab.example.com/" \
  --token "glrt-XXXXXXXX" \
  --executor shell \
  --tag-list "linux"

sudo usermod -aG docker gitlab-runner  # если нужен docker внутри джоб
```

На машине должен быть установлен Rust:
`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
и `mingw-w64` для Windows-джобы:
`sudo apt install mingw-w64` (или эквивалент для вашего дистрибутива).

---

## 6. Проверка пайплайна

После регистрации раннеров:

1. Сделайте push в GitLab (`git remote add origin <URL>`, `git push -u origin master`).
2. Откройте **Build → Pipelines** — должен запуститься пайплайн:
   - `test:linux` → `build:linux` → `package:deb` (зелёные)
   - `build:windows` (зелёный, кросс-сборка)
   - `build:macos` — будет в статусе *pending/stuck* (ждёт тег `macos`) и
     автоматически пропустится как `allow_failure`.
3. Артефакты появятся в разделе **Pipelines → <пайплайн> → Job artifacts**:
   - `artifacts/linux/SendeREST-linux-x86_64`
   - `artifacts/deb/sendrest-linux-amd64.deb`
   - `artifacts/windows/SendeREST-windows-x86_64.exe`
   - `artifacts/dmg/SendeREST-macos.dmg` (при наличии macOS-раннера)

---

## 7. Частые проблемы

| Проблема | Решение |
|---|---|
| Джоба висит в *pending* (stuck) | Теги джобы не совпадают с тегами раннера. Проверьте теги в Settings → CI/CD → Runners. Уберите `tags` из джобы или включите «Run untagged jobs» у раннера. |
| `docker: command not found` в джобе | Раннер зарегистрирован как `shell`, а не `docker`. Перерегистрируйте с `--executor docker`. |
| Медленные сборки | Проверьте, что cache работает (в логе джобы секция «Restoring cache»). Первая сборка всегда долгая (~5–10 мин), следующие быстрее. |
| Ошибка `hdiutil` в macOS-джобе | macOS-джоба требует GUI-сессию/диск. Проверьте, что раннер запущен от пользователя с правами на `hdiutil`. |
| Windows: linker не найден | В кросс-сборке используется mingw (`x86_64-w64-mingw32-gcc`). Он устанавливается в `before_script` джобы автоматически. |

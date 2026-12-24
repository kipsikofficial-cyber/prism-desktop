# Миграция с Prism Black 5.x / 6.0.2 на Prism Black 7.0.0

Обновление полностью обратно совместимо и **не удаляет** существующие данные.

## Что сохраняется автоматически
1. **Чаты, проекты, настройки, визуализации (3D Brain и T-800), правила и артефакты:** хранятся в WebView `localStorage` (`prism_black_ru_exec_v3`) под тем же идентификатором приложения `local.prismblack.studio`.
2. **Существующая авторизация и ключи API (`config.json`):**
   - `openai_key`, `anthropic_key`, `gemini_key`, `prompter_key`, `google_account`, `google_client_id`, `proxy`, `execution_policy` сохраняются нетронутыми в `~/Library/Application Support/PrismBlackRU/config.json` (macOS) или `%APPDATA%\PrismBlackRU\config.json` (Windows).
   - При первом запуске Prism 7.0 автоматически импортирует их в мульти-аккаунтный реестр `accounts.json` как `is_legacy_default: true` без перезаписи.
3. **Нативные CLI-сессии:** `~/.codex`, `~/.claude`, `~/.gemini` и хранилище `agy` не перемещаются и не перезаписываются. Дополнительные CLI-аккаунты того же провайдера получают изолированные каталоги в `<PrismBlackRU>/sessions/<provider>/<account_id>/`.
4. **Dot-состояние и плагины:** `dot_state.json`, `verified_models.json` и `~/.prism-black/plugins/*.json` сохраняются и продолжают работать.

## Как обновиться
- **macOS (Apple Silicon / Intel):** распакуйте архив и запустите `update-macos.command`. Скрипт проверит `CHECKSUMS.sha256`, очистит только устаревший артефакт `prism-black-ru` (сохраняя скомпилированные зависимости), соберёт с `--locked`, сверит `CFBundleShortVersionString` и заменит `/Applications/Prism Black RU.app` с защитой отката `.prev`.
- **Windows:** распакуйте архив и запустите `scripts\update-windows.bat`. Скрипт проверит `CHECKSUMS.sha256`, удалит старые `.exe` из папки `release\bundle\nsis`, соберёт NSIS с `--locked`, закроет запущенный экземпляр, установит ровно новую версию и перезапустит приложение.
- **Внутри приложения:** Настройки → Обновление из ZIP (проверяет SHA-256 манифест, блокирует даунгрейд, выполняет сборку с `--locked`).

## Новые файлы хранилища в `<PrismBlackRU>/`
- `accounts.json` + `accounts_secrets.json` (`0600`) — мульти-аккаунты и политика роутинга.
- `services.json` + `services_secrets.json` (`0600`) — проверенные OAuth/API-аккаунты внешних сервисов.
- `memory.json` (`0600`) — общая умная память с разделением `personal` и `work_project`.
- `tasks/` (`0700`) — чекпоинты Task Continuity Engine и журналы операций.
- `workspaces/` (`0700`) — снимки рабочих пространств, Git-состояние и история терминала.

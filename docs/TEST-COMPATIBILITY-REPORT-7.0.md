# Prism Black 7.0.0 — Честный отчёт о тестировании и совместимости

## 1. Реально выполненные и пройденные проверки (macOS arm64, Apple Silicon)

| Проверка | Тип | Статус | Детали |
|---|---|---|---|
| `cargo test --offline --locked` | Реальные Rust unit & integration тесты | **PASS** | Все 37 тестов (19 базовых + 18 новых: мульти-аккаунтная изоляция, бюджет API, приоритет резервных аккаунтов того же провайдера `ChatGPT 1 → 2 → 3 → Claude → Gemini`, кросс-провайдерный fallback, `Retry-After` сек + RFC 7231 HTTP-date, честный выбор экономной модели, идемпотентность, Task Continuity recovery + защита от дублей, Workspace snapshots с исключением `.env`/`.pem`, Shared Memory с блокировкой секретов и изоляцией `work_project`, OAuth PKCE S256 + запрет неподтверждённых сервисов, реальный MCP JSON-RPC 2.0 stdio handshake, Universal Tool System, `updater.rs` semver & archive traversal). |
| `cargo build --release --offline --locked` | Реальная нативная сборка Rust/Tauri на macOS arm64 | **PASS** | Полная release-компиляция бинарника `prism-black-ru` с рекурсивным отслеживанием `dist/` в `build.rs` и неизменяемым `Cargo.lock`. |
| `node tests/plugins-router.cjs` | Автотест (Node VM) | **PASS** | Релевантные навыки, слэш-команды, бюджет 3 навыка, on-demand lookup. |
| `node tests/ui.cjs` | Автотест (Node VM) | **PASS** | Проверка синтаксиса всех скриптов (`dist/scripts/*.js` включая `prism-v7.js`), восстановление прерванного чата, `QuotaExceededError`, повреждённое хранилище, coalescing, 30/60/120 Hz. |
| `node tests/portrait.cjs` | Автотест (Node VM + реальные GLB) | **PASS** | Загрузка `endoskeleton.glb` и `endoskeleton-hud.glb` (177 372 треугольника), 3D Brain + T-800 lifecycle, ровно 149 GL-аллокаций / 149 удалений. |
| `node tests/prism-v7.cjs` | Автотест (Node VM + статическая проверка скриптов) | **PASS** | Personal mode provider selector, честный выбор `gpt-6.2-instant` (без подмены), нижний левый переключатель аккаунтов, баннер авто-переключения, исправление `parsePcActions` в Dot, проверка `build.rs` и установщиков macOS/Windows. |
| `shasum -a 256 -c CHECKSUMS.sha256` | Проверка целостности архива | **PASS** | 100% файлов исходного дерева и итогового ZIP-архива совпадают с `CHECKSUMS.sha256`, включая `src-tauri/Cargo.lock`. |

## 2. Что НЕ тестировалось вживую (честные ограничения среды)

1. **Живые внешние OAuth 2.0 / API вызовы к сторонним облакам:** в изолированной тестовой среде без доступа к сети и без реальных пользовательских учётных записей не выполнялись живые HTTP-вызовы к Gmail, Google Drive/Calendar/Docs/Sheets, GitHub, Notion, Slack, Outlook/OneDrive, Dropbox, OpenAI/Anthropic/Gemini API. Их OAuth PKCE S256 URL-генерация, валидация состояния, роутинг, схемы native function calling и права доступа покрыты детерминированными unit-тестами; живая работа требует реальных OAuth-приложений/токенов пользователя (см. `docs/SETUP-OAUTH-7.0.md`).
2. **Нативная сборка Windows NSIS (`.exe`):** выполнялась на macOS arm64; скрипты `scripts/build-windows.bat`, `scripts/update-windows.bat` и Windows-ветка `src-tauri/src/updater.rs` проверены статически и тестами, но не запускались на физической машине Windows.
3. **Упаковка macOS `.app` через `cargo tauri build`:** нативный release-бинарник Rust (`cargo build --release --offline --locked`) скомпилирован и проверен полностью; финальная упаковка `.app` с `codesign` в `/Applications` выполняется пользователем локально через `update-macos.command`.
4. **Доступность модели `GPT-6.2 Instant`:** Prism 7.0 приоритизирует `gpt-6.2-instant` в Personal Mode **только** если подключённый аккаунт OpenAI/ChatGPT реально возвращает эту модель в списке доступных моделей. Если провайдер её не отдаёт, выбирается ближайшая реально доступная экономная модель (`gpt-5-mini`, `gpt-4.1-mini` и т.д.) под её настоящим именем.
5. **Миграция живых OS-процессов в песочнице:** произвольные запущенные процессы не могут переноситься между несвязанными средами/контейнерами. Prism сохраняет файлы рабочего пространства, Git-диффы, историю команд и чекпоинты задач, безопасно продолжая работу на следующем аккаунте.

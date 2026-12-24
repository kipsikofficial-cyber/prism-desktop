# Prism v9.3.17 (macOS & Windows)

Нативное десктоп-приложение на **Rust + Tauri v2** для **macOS** (Apple Silicon / Intel) и **Windows** (x64) с поддержкой **Gemini**, **ChatGPT**, **Claude** и OpenAI-compatible API, тремя темами (**Liquid Glass**, **Минимал**, **Терминал**), режимами **«Личное»** и **«Работа»**, локальной историей без потерь и полной двусторонней синхронизацией чатов с **Prism Android** по QR-коду.

## Главные возможности v9.3.17
- **Чистый стартовый экран входа**: чёрный фон `#050507`, логотип Prism по центру и цветные стеклянные панели входа для **Gemini**, **ChatGPT**, **Claude** и **Prism ID** (плюс работа локально без облака).
- **Настоящий SSE-стриминг и стабильность чата**: потоковый вывод для API-ключей с раздельными общим и per-chunk idle-таймаутами, честное сохранение частичного текста при обрыве, защита от HTML `200 OK`, отсутствие скрытых повторных списаний.
- **Полная 2-сторонняя синхронизация с Android**: слияние всех чатов по UUID + `revision` + tombstones без потерь и без передачи API-ключей, управление ПК через ИИ-агента.
- **Студия оформления и Настройки**: визуальные карточки 3 тем с мини-превью, Светлая/Тёмная/Авто палитра, выбор акцентного цвета, размера шрифта, ширины колонки и 1-клик экспорт чатов в JSON.

## Установка на macOS
```bash
ARCHIVE="$HOME/Downloads/Prism-9.3.17-macOS-Windows.zip" \
  && [ -f "$ARCHIVE" ] \
  && TMP_DIR="$(mktemp -d /tmp/prism_install.XXXXXX)" \
  && unzip -oq "$ARCHIVE" -d "$TMP_DIR" \
  && xattr -dr com.apple.quarantine "$TMP_DIR" \
  && bash "$TMP_DIR/Prism-9.3.17-macOS-Windows/Install-Prism-macOS.command"
```

## Установка на Windows
1. Распакуй `Prism-9.3.17-macOS-Windows.zip` в папку без кириллицы (например `C:\Prism`).
2. Запусти двойным кликом **`Install-Prism-Windows.bat`** — установщик сам проверит/поставит Node.js, Rust и C++ Build Tools, проверит `CHECKSUMS.sha256`, соберёт `--locked` и запустит Prism.

## Публикация на GitHub и автосборка релизов
В архиве **`Prism-9.3.17-GitHub-Repo.zip`** файлы лежат прямо в корне репозитория с готовым `.github/workflows/build.yml`:
```bash
git init -b main
git add .
git commit -m "Release Prism v9.3.17"
git tag v9.3.17
git push -u origin main --tags
```
После пуша тега `v9.3.17` GitHub Actions сам прогонит все тесты (Node + Rust + SHA-256) и соберёт готовые установщики:
- `macOS Apple Silicon (.dmg)`
- `macOS Intel (.dmg)`
- `Windows x64 (.exe / .msi)`

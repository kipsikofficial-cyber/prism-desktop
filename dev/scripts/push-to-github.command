#!/bin/bash
set -euo pipefail

# Переходим в корень проекта независимо от того, запущен скрипт из корня или из dev/scripts
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
if [ -f "$SCRIPT_DIR/src-tauri/tauri.conf.json" ]; then
  ROOT_DIR="$SCRIPT_DIR"
elif [ -f "$SCRIPT_DIR/../../src-tauri/tauri.conf.json" ]; then
  ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
else
  echo "Ошибка: не найден src-tauri/tauri.conf.json"
  exit 1
fi
cd "$ROOT_DIR"

REPO_URL="${PRISM_REPO_URL:-https://github.com/kipsikofficial-cyber/prism-desktop.git}"
VERSION="v$(python3 -c 'import json; print(json.load(open("src-tauri/tauri.conf.json"))["version"])')"

echo "=== Публикация Prism ($VERSION) в GitHub (main + Release) ==="

# 1. Проверяем/обновляем CHECKSUMS.sha256, чтобы GitHub Actions verify прошёл без ошибок
if ! shasum -a 256 -c CHECKSUMS.sha256 >/dev/null 2>&1; then
  echo "Пересчитываю CHECKSUMS.sha256..."
  bash ./dev/scripts/generate-checksums.sh
fi

# 2. Подключаемся к репозиторию с сохранением истории ветки main (без потери прошлых коммитов)
if [ ! -d ".git" ]; then
  git init -b main
  git remote add origin "$REPO_URL"
  echo "Подтягиваю историю origin/main..."
  if git fetch origin main --depth=1 2>/dev/null; then
    git reset --soft origin/main
  fi
else
  git branch -M main
  git remote set-url origin "$REPO_URL" 2>/dev/null || git remote add origin "$REPO_URL"
fi

# 3. Коммитим все изменения в main
git add -A
if ! git diff --cached --quiet; then
  git commit -m "Release $VERSION: Windows CLI stdin/.cmd fix & workspace cwd restore"
else
  echo "Изменений для нового коммита нет — использую текущий HEAD."
fi

# 4. Отправляем ветку main и тег релиза (тег v* запускает сборку .dmg/.exe/.msi и GitHub Release)
echo "Отправляю ветку main на GitHub..."
git push -u origin main

echo "Создаю и отправляю тег $VERSION для автоматического GitHub Release..."
git tag -f "$VERSION"
git push -f origin "$VERSION"

echo ""
echo "Готово! Ветка main и тег $VERSION отправлены на GitHub."
echo "GitHub Actions уже собирает установщики для Windows (.exe/.msi) и macOS (.dmg) и выложит их в Releases."
echo "Actions:  https://github.com/kipsikofficial-cyber/prism-desktop/actions"
echo "Releases: https://github.com/kipsikofficial-cyber/prism-desktop/releases"
open "https://github.com/kipsikofficial-cyber/prism-desktop/actions" 2>/dev/null || true

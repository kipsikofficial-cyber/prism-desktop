#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."

REPO_URL="https://github.com/kipsikofficial-cyber/prism-desktop.git"
VERSION="v5.1.0"

echo "=== Загрузка Prism Black RU ($VERSION) на GitHub ==="
if [ ! -d ".git" ]; then
  git init -b main
  git remote add origin "$REPO_URL"
else
  git remote set-url origin "$REPO_URL" 2>/dev/null || git remote add origin "$REPO_URL"
fi

git add -A
if ! git diff --cached --quiet; then
  git commit -m "Release $VERSION: Multi-Agent Room & Sandbox"
else
  echo "Нет новых изменений для коммита."
fi

echo "Отправляю ветку main на GitHub..."
git push -u origin main --force-with-lease || git push -u origin main

read -r -p "Создать тег $VERSION, чтобы GitHub сразу оформил Release с .exe и .dmg? [Y/n]: " ans
ans=${ans:-Y}
if [[ "$ans" =~ ^[YyДд]$ ]]; then
  git tag -f "$VERSION"
  git push -f origin "$VERSION"
  echo "Тег $VERSION отправлен — сборка и релиз запущены!"
fi

echo "Открываю страницу GitHub Actions..."
open "https://github.com/kipsikofficial-cyber/prism-desktop/actions" 2>/dev/null || true
echo "Готово! Через ~6–10 минут установщики появятся в Actions / Releases."

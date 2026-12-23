# Prism Black 7.0 — Настройка OAuth 2.0 и внешних сервисов

Prism Black 7.0 подключает внешние сервисы только через официальные API и OAuth 2.0 (PKCE S256 + проверка `state` через локальный loopback `http://127.0.0.1:<port>/oauth/callback`) либо официальные токены доступа. Статус **«Подключено»** отображается строго после реальной проверки токена через официальный endpoint провайдера.

## 1. Google Workspace (Gmail, Google Drive, Google Calendar, Google Docs, Google Sheets)
- **Требования:** проект в [Google Cloud Console](https://console.cloud.google.com/) с включёнными API (Gmail API, Drive API, Calendar API, Docs API, Sheets API) и созданным **OAuth 2.0 Client ID** (тип *Desktop app*).
- **Настройка в Prism:** откройте переключатель аккаунтов (внизу слева) → **Сервисы** → выберите `Google` → введите Client ID (и Client Secret при наличии) → нажмите **Сохранить OAuth App**.
- Если в Prism 6.x уже был настроен Google OAuth (`config.json`), он автоматически переиспользуется без повторного ввода.
- Можно подключать несколько независимых Google-аккаунтов (например, личный и рабочий Gmail).

## 2. Microsoft 365 (Outlook, OneDrive)
- **Требования:** регистрация приложения в [Microsoft Entra ID / Azure Portal](https://portal.azure.com/).
- **Тип Redirect URI:** *Mobile and desktop applications* → `http://127.0.0.1` (RFC 8252 loopback).
- **Delegated Permissions (Microsoft Graph):** `openid`, `email`, `profile`, `offline_access`, `User.Read`, `Mail.Read`, `Mail.Send`, `Calendars.Read`, `Files.Read`.
- **Настройка в Prism:** **Сервисы** → `Microsoft Entra` → введите Application (client) ID → **OAuth вход**.

## 3. GitHub
- **Вариант A (быстрый):** официальный Fine-grained или Classic Personal Access Token (`github_pat_` / `ghp_`) с правами `read:user`, `repo` → кнопка **Токен** (проверяется через `GET https://api.github.com/user`).
- **Вариант B (OAuth App):** создайте OAuth App в GitHub Developer Settings, сохраните Client ID + Secret и используйте **OAuth вход**.

## 4. Notion
- **Вариант A (быстрый):** Internal Integration Token (`ntn_` / `secret_`) из `notion.so/my-integrations` + выдача доступа к нужным страницам → кнопка **Токен** (проверяется через `GET https://api.notion.com/v1/users/me`).
- **Вариант B (Public OAuth):** Client ID + Secret из Notion Public Integration.

## 5. Slack
- **Вариант A (быстрый):** Bot/User OAuth Token (`xoxb-` / `xoxp-`) из `api.slack.com/apps` с правами `channels:read`, `channels:history`, `chat:write` → кнопка **Токен** (проверяется через `POST https://slack.com/api/auth.test`).
- **Вариант B (OAuth v2):** Client ID + Secret Slack App.

## 6. Dropbox
- **Требования:** приложение в [Dropbox App Console](https://www.dropbox.com/developers/apps) с правами `account_info.read`, `files.metadata.read`, `files.content.read` и loopback redirect `http://127.0.0.1`.
- Поддерживается OAuth 2.0 + PKCE (`token_access_type=offline` с refresh token) и прямой access token.

## Права доступа и безопасность
- По умолчанию для каждого подключённого сервиса включено только **чтение** (`allow_read = true`), а **запись** (`allow_write = false`: отправка писем, создание задач/событий, публикация сообщений) требует явного разрешения пользователя.
- Токены и Client Secrets хранятся отдельно в `services_secrets.json` (права `0600` на macOS/Linux) и никогда не передаются во фронтенд и никогда не попадают в общую память AI.

# Prism ID Cloud Sync Contract (v9.3.0)

## Compatibility Notice
`dev/scripts/cloud-relay.mjs` is a legacy LAN/relay script and **does NOT implement** the `/api/auth/*` or `/api/cloud/*` endpoints expected by the Prism ID client. Do not treat `cloud-relay.mjs` as a compatible Prism ID cloud backend.

For local contract testing without real credentials or any external VPS calls, use the standalone mock server:
```bash
node dev/scripts/mock-cloud-server.mjs
```

## Transport & Security Requirements
- **HTTPS only** (`https://`) with full TLS certificate verification. Plain `http://` is rejected for all non-loopback hosts.
- **Zero provider secrets in cloud payloads**: API keys, CLI OAuth tokens, `.codex/auth.json`, `.gemini/oauth_creds.json`, `.claude/.credentials.json`, and passwords are **never** collected or uploaded. Each device authorizes AI providers independently through official mechanisms.
- **Google OAuth**: `/api/auth/google` MUST verify a real signed Google OAuth `idToken` on the server (signature, `aud`, `iss`, `exp`). Email-only payloads are rejected with `401`.

## Endpoints
- `POST /api/auth/register` — `{ login, password, name }` → `200 { ok: true, token, user: { id, login, name } }`
- `POST /api/auth/login` — `{ login, password }` → `200 { ok: true, token, user }` | `401`
- `POST /api/auth/google` — `{ idToken }` → `200 { ok: true, token, user }` | `401`
- `GET /api/cloud/pull` (`Authorization: Bearer <token>`) → `200 { ok: true, version, snapshot, updatedAt }` | `401` | `503`
- `POST /api/cloud/push` (`Authorization: Bearer <token>`) — `{ baseVersion, snapshot }` → `200 { ok: true, version }` | `409 { ok: false, serverVersion, snapshot }` | `503`

## Snapshot Schema (Lossless, Secret-Free)
- No 80-chat or 60-message cap: contains full `convs`, `deletedIds`, `projects`, and non-secret UI `profile`/`settings`.
- Client separates **Auth State** (`signed_out` | `signed_in`) from **Sync State** (`idle` | `syncing` | `synced` | `error`). An HTTP `503` or timeout during sync never marks the account as "Синхронизировано".

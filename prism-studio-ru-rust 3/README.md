# Prism Black

A fast, OLED-first desktop AI workspace built with **Rust** and **Tauri v2** for **macOS** and **Windows**.

> Independent desktop client (`v4.10.0`) by **PARALLAX**. Not affiliated with or endorsed by Google LLC, OpenAI, or Anthropic.

## Key Features

- **Multi-provider workspace:** Connect **Google (Antigravity / Gemini)**, **OpenAI (ChatGPT / Codex)**, and **Anthropic (Claude)** via browser CLI sign-in or direct API keys (`AIza…`, `AQ.…`, `sk-…`). Only verified connected accounts and accessible models are used.
- **Dot companion & voice calls (Codex-style UI):** Shown only when an eligible paid ChatGPT / Codex account is connected. Includes live voice calls with microphone level equalizer, `Auto` / `Record` / `Web` speech capture modes, hold-`Space` push-to-talk, OS permission shortcuts, and a multi-tier transcription fallback (`dot_transcribe_audio`: OpenAI Transcriptions API when an API key is configured, native macOS Apple `Speech`, or optional `whisper-cli` on `PATH`).
- **Sticky flagship model selection:** Remembers your selected model across transient catalog refreshes, active conversations, restarts (`verified_models.json`, `0600`), and downgraded failovers.
- **Cross-provider automatic failover:** When the active provider fails with a fallback-eligible error (`RATE_LIMIT`, `MODEL_QUOTA_EXHAUSTED`, `ACCOUNT_QUOTA_EXHAUSTED`, `PROVIDER_UNAVAILABLE`, `AUTH_ERROR`, `NETWORK_ERROR`, `TIMEOUT`, or `MODEL_NOT_AVAILABLE`), Prism automatically routes the request to the next **independent connected provider** (`Google ↔ OpenAI ↔ Anthropic`) rather than masking it as a same-company switch. Candidates are scored by capability tier, context window fit, coding/reasoning suitability, and priority order; if no equal-tier model is available, Prism picks the closest alternative and displays an explicit downgrade notice. Only 1 connected provider means no fake switching; `INVALID_REQUEST`, `UNKNOWN_ERROR`, and user cancellations never switch providers unnecessarily. Cooldowns prevent hammering already-exhausted providers and automatically return to your primary provider after recovery (unless **Stay on fallback model** is enabled).
- **10-category error diagnostics (no false exit-code-3 quota alerts):** CLI exit code `3` is never assumed to mean exhausted quota. Prism parses `AGY_ERROR` JSON plus combined redacted `stderr`/`stdout` and classifies every failure into `RATE_LIMIT`, `MODEL_QUOTA_EXHAUSTED`, `ACCOUNT_QUOTA_EXHAUSTED`, `PROVIDER_UNAVAILABLE`, `AUTH_ERROR`, `NETWORK_ERROR`, `TIMEOUT`, `MODEL_NOT_AVAILABLE`, `INVALID_REQUEST`, or `UNKNOWN_ERROR` (with redacted diagnostic output when the cause cannot be confirmed).
- **Transparent quota reporting:** Read-only quota telemetry (`src-tauri/src/quotas.rs`) cleanly distinguishes `complete`, `partial` (incomplete windows — explicitly never treated as exhausted), `rate_limited`, `model_exhausted`, `account_exhausted`, `unavailable`, and `unknown`.
- **Persistent Antigravity streaming (`src-tauri/src/agy_session.rs`):** Keeps a pre-warmed `agy --input-format stream-json --output-format stream-json --disable-slash-commands` session alive, reuses `conversation_id` across turns, sends casual greetings verbatim without heavy wrappers, and streams tokens/thoughts live over the `prism-stream` event (keeping `orchestrator` on one-shot execution).
- **Redesigned Settings with search:** Six clear categories (**General**, **Providers**, **Failover**, **AI & Actions**, **Appearance**, **Advanced**) with global instant search, plain-language descriptions, impact tags, warnings for autonomous execution, unified provider health/quota cards, and a redacted diagnostic & failover event history.
- **Timeouts (aligned across UI, Rust backend, and docs):**
  - **AI requests** (`api.rs`, `agy_session.rs`): configurable in **Settings → AI & Actions** (`5 min`, `10 min`, `30 min`, or the default maximum ceiling of **60 minutes / 3,600 s** — infinite blocking is disabled; stop any request immediately with `■` or `Esc`).
  - **Standard shell commands** (`actions.rs` `DEFAULT_SHELL_TIMEOUT_SECS`): **10 minutes (600 s)**.
  - **Long build commands** (`actions.rs` `BUILD_SHELL_TIMEOUT_SECS` — Cargo, Tauri, Gradle, Xcode, Flutter, npm/vite/next, PyInstaller, Docker, FFmpeg, etc.): **60 minutes (3,600 s)** finite hard cap (no `wait_secs = 0` infinite waits; immediately cancelable).
  - **Public URL fetches** (`actions.rs` `fetch_url`): **12 s** per hop (8 s connect timeout, max 4 verified redirects).
  - **HTTP connect timeout** (`api.rs` `build_client`): **20 s**.
- **Single-button in-place prompt improver (`✦`):** Rewrites drafts inside the input box via fast Gemini Flash endpoints with one-click Undo (`↩`).
- **Bilingual UI (English / Russian):** Defaults to **English** and switches live in **Settings → General**.
- **Built-in dependency checker:** Inspects Node.js, npm, Git, Python 3, provider CLIs, Rust/Cargo, Tauri CLI v2, Java JDK, and FFmpeg inside **Settings → Advanced**.

## Security Model

- **Backend-enforced Read-only mode (`config.rs`, `policy.rs`, `lib.rs`):** Execution mode (`read_only`, `ask`, `auto`) is stored in `config.json` (`chmod 0600` on Unix) and checked directly in Rust before every action, file write, shell command, checkpoint operation, terminal launch, or dependency install, taking the strictest value between stored backend state and the incoming request hint.
- **Shell tokenizer & evasion defense (`policy.rs`):** Commands are parsed into unquoted/unescaped segments across quotes, backslash escapes, pipes (`|`), lists (`;`, `&&`, `||`), output redirections (`>`, `>>`), transparent wrappers (`env`, `xargs`, `command`, `nohup`, `timeout`), nested shells (`sh -c`, `bash -lc`, `eval`, `powershell -Command`), and recursively inspected command substitutions (`$(...)`, `` `...` ``, `<(...)`, `>(...)`). Destructive OS commands, split flags (`rm -r -f /`), zero-space pipes (`curl …|sh`), `$IFS` obfuscation, ANSI-C hex quoting, encoded PowerShell flags, redirections into system paths, and `.ssh`/`.gnupg`/`.aws`/`keychains` paths remain blocked regardless of UI mode.
- **Permission re-checks:** Actions re-validate policy right before execution, and desktop cursor/keyboard actions re-check OS Accessibility permissions immediately prior to dispatch.
- **SSRF & DNS-rebinding protection (`policy.rs`, `actions.rs`, `api.rs`):** `fetch_url` validates every hop manually (`redirect::Policy::none()`, max 4 hops), forbids `https → http` downgrades, rejects userinfo (`@`), non-80/443 ports, obfuscated decimal/hex/octal IPs, internal domains, and private/loopback/link-local/CGNAT/IPv4-mapped IPv6 addresses, and pins each hop to its validated resolved `SocketAddr` via `resolve_to_addrs()`.
- **Content Security Policy (`src-tauri/tauri.conf.json`):** Restrictive CSP replaces `"csp": null` (`frame-src 'none'`, `object-src 'none'`, `base-uri 'self'`, `form-action 'self'`, constrained `connect-src`/`img-src`/`media-src`). Note: `'unsafe-inline'` remains present for `script-src` and `style-src` because the UI ships as a single static `dist/index.html` without an asset bundler.
- **Child process cleanup:** CLI and shell subprocesses are isolated in their own Unix process group (`setpgid(0, 0)`) and terminated cleanly as a process tree (`SIGTERM` → `SIGKILL` on Unix; `taskkill /T /F` on Windows) on cancel, timeout, drop, and app exit (`RunEvent::Exit`).
- **Update integrity & rollback (`updater.rs`, `update-macos.command`):** Rejects ZIP path traversal and symlinks, enforces app identifier `local.prismblack.studio`, blocks accidental version downgrades by default (opt-in `allow_downgrade`), verifies every source file against `CHECKSUMS.sha256` (plus optional Node.js `SHASUMS256.txt` and optional user-supplied ZIP SHA-256), and performs atomic `.prev` app-bundle replacement with automatic rollback on failure. *Limitation:* local source ZIP releases are SHA-256 integrity-verified rather than signed with an Apple Developer certificate or embedded publisher signing key (optional `minisign` hook activates if `PRISM_UPDATE_PUBKEY` and `<archive>.zip.minisig` are provided).
- **Secret redaction:** Known API key and bearer token prefixes (`sk-`, `AIza`, `AQ.`, `ya29.`, `eyJhbGci`, `gho_`) are redacted from surfaced errors and the frontend diagnostic log. API keys are never hardcoded.

## Project Architecture

```text
prism-studio-ru-rust/
├── CHECKSUMS.sha256             # SHA-256 manifest verified before updates/builds
├── dist/index.html              # Single-file frontend (OLED UI, cross-provider failover, redesigned Settings)
├── .gitignore                   # Excludes build artifacts, OS files, keys & local state
├── LICENSE                      # MIT License (PARALLAX)
├── SECURITY.md                  # Responsible disclosure & security defaults
├── src-tauri/
│   ├── Info.plist               # macOS Microphone & Speech Recognition privacy descriptions
│   ├── Entitlements.plist       # macOS audio-input & network-client entitlements
│   ├── Cargo.toml               # Rust dependencies (Tauri v2, tokio, reqwest, serde, sysinfo)
│   ├── tauri.conf.json          # Window config, CSP, bundle icons, Windows WebView2 bootstrapper
│   └── src/
│       ├── lib.rs               # Tauri command registry, backend ExecutionMode enforcement & exit cleanup
│       ├── agy_session.rs       # Persistent pre-warmed Antigravity CLI stream-json session manager
│       ├── api.rs               # Provider routing, structured errors, finite timeout ceiling (3,600 s)
│       ├── actions.rs           # Action runner, DNS-pinned fetch_url, process-tree cleanup, 600s/3600s caps
│       ├── policy.rs            # ExecutionMode::ReadOnly, shell tokenizer, path & SSRF validation
│       ├── oauth.rs             # CLI auth bridge, 10-category structured error taxonomy & secret redaction
│       ├── quotas.rs            # Read-only live quota import & complete/partial/exhausted classification
│       ├── models.rs            # Live model discovery & family-grouped sorting
│       ├── media.rs             # Local media preview, Gemini/OpenAI image & video helpers
│       ├── deps.rs              # Runtime environment probe & user-space installer
│       ├── prompter.rs          # In-place fast Gemini Flash prompt rewriter
│       ├── desktop_control.rs   # Optional screen capture, cursor & keyboard automation
│       ├── system_ops.rs        # Metrics, workspace files, terminal launcher & checkpoints
│       ├── config.rs            # Local config.json storage (keys + execution_policy, chmod 0600 on Unix)
│       ├── dot.rs               # Dot eligibility, local dot_state.json, OpenAI TTS & multi-tier STT
│       └── updater.rs           # Safe ZIP upgrade with symlink guard, semver check, SHA-256 & rollback
├── update-macos.command         # Verified incremental macOS build & atomic install into /Applications
├── build-macos.command          # Mirror of update-macos.command
├── share-macos.command          # Build shareable .dmg installer
├── build-windows.bat            # Build & update on Windows
├── share-windows.ps1            # Build shareable Windows NSIS setup .exe
└── .github/workflows/build.yml  # CI workflow for macOS & Windows bundles
```

## Build & Update

### macOS (Apple Silicon & Intel)

- **Install or update:** unzip the archive and double-click **`update-macos.command`** (reuses `~/Library/Application Support/PrismBlackRU/cargo-target`; chats, settings, and sessions stay intact). Flags: `--allow-downgrade`, `--skip-checksum`.
- **Shareable `.dmg`:** double-click **`share-macos.command`**.

### Windows (x64)

- **Install or update:** double-click **`build-windows.bat`**.
- **Shareable `.exe`:** run **`share-windows.ps1`** (or double-click `share-windows.bat`).

## License

MIT

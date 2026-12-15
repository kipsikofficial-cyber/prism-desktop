Prism Black

A fast, OLED-first desktop and mobile AI workspace built with Rust and Tauri v2 for macOS, Windows, and Android.

Independent client (v5.1.0) by PARALLAX. Not affiliated with or endorsed by Google LLC, OpenAI, or Anthropic.

Key Features

Multi-Agent Room & Networked Sandbox

Autonomous Multi-Agent Room: Give your project folder and goal to multiple models at once (e.g., Gemini, Claude, GPT/Codex). Models autonomously assign roles (Architect, Developer, Reviewer/Tester), break the project into a structured checklist, collaborate through a 4-stage pipeline (1. Roles & Plan → 2. Discussion → 3. Sandbox → 4. Done), and pass work directly between each other.

Full User Control: Monitor progress live, toggle Pause between stages, pause/resume/stop execution at any time, and steer the team mid-run via the live intervention input.

Isolated Networked Sandbox (src-tauri/src/sandbox.rs): Runs agent shell and build commands inside a resource-capped Docker or Podman container (--memory=2g --cpus=2, mounted /workspace, toggleable --network=bridge|none), with automatic fallback to an isolated local project directory when no container engine is installed. Inline terminal cards display exit codes, engine badges, and trimmed stdout/stderr.

Android Companion & Desktop LAN Bridge

Desktop LAN Bridge (src-tauri/src/bridge.rs): Built-in zero-dependency HTTP/JSON gateway on port 17890 protected by constant-time Bearer token auth (PRISM-XXXX-XXXX) and one-click prism-bridge:// pairing from Room → Android Bridge.

Prism Black Android (APK): Companion OLED mobile app (Capacitor 6, auto-built via GitHub Actions) featuring Chat with model handoff, Multi-Agent Room, Desktop Bridge pairing, and a live Remote Sandbox Terminal to execute commands on your PC over Wi-Fi LAN—or from anywhere via Tailscale or Cloudflare Tunnel.

Smart Model Handoff & Coding Workspace

Seamless Model Switching: Each chat maintains structured task state (goal, completed, pending, files, rollingSummary) with an inspectable Task Context Drawer, so switching from Gemini to Claude or GPT mid-task preserves full awareness of what is done and what remains.

Built-in Code Runner & Package Installer (src-tauri/src/code_runner.rs): Detect runtimes, install packages, and execute code directly inside the workspace editor with process stop/cleanup support.

Dual-Model «Think → Build» Mode: Optionally pair a reasoning model for planning with a coding model for execution.

Multi-Provider Workspace & Automatic Failover: Connect Google (Antigravity / Gemini), OpenAI (ChatGPT / Codex), and Anthropic (Claude) via browser CLI sign-in or direct API keys (AIza…, AQ.…, sk-…). Automatic cross-provider failover routes eligible errors (RATE_LIMIT, MODEL_QUOTA_EXHAUSTED, PROVIDER_UNAVAILABLE, NETWORK_ERROR, TIMEOUT, etc.) to the next independent connected provider with explicit downgrade notices and cooldown recovery.

Persistent Antigravity Streaming (agy_session.rs) & 10-Category Error Diagnostics: Pre-warmed stream-json sessions with live token/thought streaming, accurate 10-category error classification (no false exit-code-3 quota alerts), and read-only live quota telemetry (quotas.rs).

Dot Voice Companion: Live voice calls with microphone level equalizer, push-to-talk, and multi-tier transcription fallback (OpenAI Transcriptions, macOS Apple Speech, or local whisper-cli) when an eligible ChatGPT / Codex account is connected.

Native Desktop Polish, Performance & Notifications

Frameless Windows Chrome & Animated First-Run Setup: Borderless native Windows window (set_decorations(false) + native shadow + custom top-right caption controls + WebView2 scroll-blur optimization) and an animated in-app First-Run Setup & Component Download screen with silent dependency installation (no terminal window popups).

Native OS Notifications & Harmonic Chimes (system_ops.rs): Sends native macOS banners, Windows Toast notifications, and Linux notify-send alerts paired with subtle Web Audio chimes when AI replies finish, agents pause for input, or errors occur.

Thermal & Battery Optimization: Timer-paced idle animations, 60fps-capped 3D Crystal-Glass WebGL2 Brain, and automatic unfocused-window CSS hibernation (prism-bg-idle) to keep laptops cool and quiet.

Native App Ergonomics: Global text-selection lock on UI chrome (with selective text selection inside messages, code blocks, terminal, and inputs), Cmd/Ctrl+A guard, monochrome hairline OLED design with 1.5px stroke SVGs, and bilingual UI (English / Russian).

Security Model

Backend-Enforced Read-Only Mode (config.rs, policy.rs, lib.rs): Execution mode (read_only, ask, auto) is stored in config.json (0600 on Unix) and validated in Rust before every file write, shell command, sandbox execution, checkpoint, or dependency install.

Shell Tokenizer & Evasion Defense (policy.rs): Parses quotes, pipes, command chains, redirections, transparent wrappers (env, xargs, nohup, timeout), nested shells, and command substitutions to block destructive OS commands and sensitive credential paths (.ssh, .gnupg, .aws, keychains).

SSRF & DNS-Rebinding Protection (actions.rs, policy.rs): Manual redirect inspection (max 4 hops), no https → http downgrades, private/loopback/link-local IP blocking, and resolved SocketAddr pinning.

Strict CSP & XSS Hardening (tauri.conf.json): Restrictive Content Security Policy (frame-src 'none', object-src 'none'), HTML attribute escaping, and blocked data:image/svg+xml Markdown image rendering.

Bridge Authentication (bridge.rs): Constant-time Bearer token verification with one-click token rotation; never binds unauthenticated endpoints.

Child Process Cleanup & Update Integrity (updater.rs): Process-tree termination on cancel/timeout/exit, SHA-256 verification against CHECKSUMS.sha256, symlink/traversal protection, and atomic rollback on macOS updates.

Project Architecture

prism-studio-ru-rust/
├── CHECKSUMS.sha256               # SHA-256 manifest verified before builds & updates
├── dist/index.html                # Single-file OLED frontend (Chat, Code, Multi-Agent Room, Bridge UI)
├── LICENSE                        # MIT License (PARALLAX)
├── SECURITY.md                    # Responsible disclosure & security defaults
├── src-tauri/
│   ├── Cargo.toml                 # Rust dependencies (Tauri v2, tokio, reqwest, serde, sysinfo, getrandom)
│   ├── tauri.conf.json            # Window config, CSP, icons, Windows NSIS & WebView2 bootstrapper
│   └── src/
│       ├── lib.rs                 # Tauri command registry, frameless Windows setup & exit cleanup
│       ├── sandbox.rs             # Docker/Podman/local isolated networked sandbox engine
│       ├── bridge.rs              # Zero-dependency LAN HTTP/JSON bridge for Prism Black Android
│       ├── code_runner.rs         # Built-in code runner & package installer
│       ├── agy_session.rs         # Persistent Antigravity CLI stream-json session manager
│       ├── api.rs                 # Multi-provider routing, structured errors & finite timeouts
│       ├── actions.rs             # Action runner, DNS-pinned fetch_url & process-tree cleanup
│       ├── policy.rs              # ExecutionMode enforcement, shell tokenizer & SSRF guard
│       ├── oauth.rs               # CLI auth bridge, 10-category error taxonomy & secret redaction
│       ├── quotas.rs              # Read-only live quota telemetry
│       ├── models.rs              # Live model discovery & family sorting
│       ├── media.rs               # Local media preview & image/video helpers
│       ├── deps.rs                # Runtime dependency scanner & silent installer
│       ├── prompter.rs            # Fast in-place prompt improver
│       ├── desktop_control.rs     # Optional screen capture & desktop input automation
│       ├── system_ops.rs          # Native OS notifications, metrics, files & checkpoints
│       ├── config.rs              # Local config.json storage (chmod 0600 on Unix)
│       ├── dot.rs                 # Dot voice companion, TTS & multi-tier STT
│       └── updater.rs             # Verified ZIP upgrade with SHA-256 & atomic rollback
├── push-to-github.command         # One-click macOS push & release tag trigger
├── build-macos.command            # Local macOS build & atomic install
├── share-macos.command            # Build shareable macOS .dmg installer
├── build-windows.bat              # Local Windows build
├── share-windows.ps1              # Build shareable Windows NSIS setup .exe
└── .github/workflows/build.yml    # Automated CI builds for macOS (.dmg) & Windows (.exe / .msi)


Automated Builds via GitHub Actions

Push the repository to main (or double-click push-to-github.command on macOS).

GitHub Actions automatically verifies CHECKSUMS.sha256 and inline JavaScript syntax, then compiles:

macOS Apple Silicon (aarch64 .dmg)

macOS Intel (x86_64 .dmg)

Windows 10/11 x64 (.exe NSIS installer with automatic WebView2 bootstrapper & .msi)

Download installers from Actions → Artifacts, or push a version tag (e.g. v5.1.0) to publish them directly under Releases.

Make sure Settings → Actions → General → Workflow permissions is set to Read and write permissions so GitHub Actions can attach installers to Releases.

Local Build

macOS (Apple Silicon & Intel)

Double-click build-macos.command (or share-macos.command to create a .dmg).

Windows 10 / 11 (x64)

Run build-windows.bat or powershell -ExecutionPolicy Bypass -File share-windows.ps1 to produce a standalone NSIS .exe installer.

License

MIT License © PARALLAX

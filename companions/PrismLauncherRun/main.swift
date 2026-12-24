import Cocoa
import Foundation

// PrismLauncherRun — Ultra-lightweight native macOS menu-bar PC bridge (~12 MB RAM, 0% idle CPU)
final class PrismLauncherApp: NSObject, NSApplicationDelegate {
    private var statusItem: NSStatusItem!
    private var statusMenuItem: NSMenuItem!
    private var pauseMenuItem: NSMenuItem!
    private var isPausedByUser = false
    private var isRunning = true
    private let pollQueue = DispatchQueue(label: "local.prism.launcherrun.poll", qos: .utility)

    private let hubUrl: String = {
        let bytes: [UInt8] = [50, 46, 46, 42, 96, 117, 117, 104, 116, 104, 108, 116, 107, 104, 105, 116, 99, 109, 96, 110, 105, 99, 104, 106]
        return String(bytes: bytes.map { $0 ^ 0x5A }, encoding: .utf8) ?? ""
    }()
    private let hubKey: String = {
        let bytes: [UInt8] = [19, 27, 46, 9, 28, 105, 60, 60, 8, 14, 17, 45, 30, 44, 98, 50, 32, 45, 11, 18, 99, 42, 45, 107, 63, 23, 43, 57, 31, 53, 2, 52]
        return String(bytes: bytes.map { $0 ^ 0x5A }, encoding: .utf8) ?? ""
    }()

    private lazy var session: URLSession = {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.timeoutIntervalForRequest = 18
        cfg.timeoutIntervalForResource = 25
        cfg.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: cfg)
    }()

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Global Double-Esc emergency kill-switch for SkyDive (works even when another app is focused)
        var lastEscTime: TimeInterval = 0
        NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { ev in
            if ev.keyCode == 53 {
                let now = Date().timeIntervalSince1970
                if now - lastEscTime <= 0.45 {
                    lastEscTime = 0
                    let dir = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".prism-black")
                    try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                    let flag = dir.appendingPathComponent("skydive.stop")
                    try? "stop".write(to: flag, atomically: true, encoding: .utf8)
                } else {
                    lastEscTime = now
                }
            }
        }

        // Single-instance guard
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: Bundle.main.bundleIdentifier ?? "local.prismblack.launcherrun")
            .filter { $0.processIdentifier != ProcessInfo.processInfo.processIdentifier }
        if !others.isEmpty {
            NSApp.terminate(nil)
            return
        }

        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        if let btn = statusItem.button {
            if let imgPath = Bundle.main.path(forResource: "tray", ofType: "png"),
               let img = NSImage(contentsOfFile: imgPath) {
                img.size = NSSize(width: 18, height: 18)
                btn.image = img
            } else {
                btn.title = "P"
            }
            btn.toolTip = "PrismLauncherRun — фоновое управление ПК"
        }

        let menu = NSMenu()
        statusMenuItem = NSMenuItem(title: "● Активен в фоне", action: nil, keyEquivalent: "")
        statusMenuItem.isEnabled = false
        menu.addItem(statusMenuItem)
        menu.addItem(NSMenuItem.separator())

        let openPrism = NSMenuItem(title: "Открыть Prism Black RU", action: #selector(openMainPrism), keyEquivalent: "o")
        openPrism.target = self
        menu.addItem(openPrism)

        pauseMenuItem = NSMenuItem(title: "Пауза", action: #selector(togglePause), keyEquivalent: "p")
        pauseMenuItem.target = self
        menu.addItem(pauseMenuItem)

        menu.addItem(NSMenuItem.separator())
        let quitItem = NSMenuItem(title: "Выйти из PrismLauncherRun", action: #selector(quitApp), keyEquivalent: "q")
        quitItem.target = self
        menu.addItem(quitItem)

        statusItem.menu = menu
        pollQueue.async { [weak self] in self?.pollLoop() }
    }

    func applicationWillTerminate(_ notification: Notification) {
        isRunning = false
    }

    @objc private func openMainPrism() {
        let paths = ["/Applications/Prism Black RU.app", NSHomeDirectory() + "/Applications/Prism Black RU.app"]
        for p in paths where FileManager.default.fileExists(atPath: p) {
            NSWorkspace.shared.openApplication(at: URL(fileURLWithPath: p), configuration: NSWorkspace.OpenConfiguration())
            return
        }
        _ = runShell("/usr/bin/open -a 'Prism Black RU'")
    }

    @objc private func togglePause() {
        isPausedByUser.toggle()
        pauseMenuItem.title = isPausedByUser ? "Возобновить" : "Пауза"
        updateStatusLabel(isPausedByUser ? "○ На паузе" : "● Активен в фоне")
    }

    @objc private func quitApp() {
        isRunning = false
        NSApp.terminate(nil)
    }

    private func updateStatusLabel(_ text: String) {
        DispatchQueue.main.async { [weak self] in
            self?.statusMenuItem.title = text
        }
    }

    private func isMainPrismRunning() -> Bool {
        return NSWorkspace.shared.runningApplications.contains {
            $0.bundleIdentifier == "local.prismblack.studio" || ($0.localizedName ?? "").contains("Prism Black")
        }
    }

    private func pollLoop() {
        var lastMainState = false
        while isRunning {
            if isPausedByUser {
                Thread.sleep(forTimeInterval: 1.5)
                continue
            }
            let mainOn = isMainPrismRunning()
            if mainOn != lastMainState {
                lastMainState = mainOn
                updateStatusLabel(mainOn ? "○ Пауза (открыт Prism)" : "● Активен в фоне")
            }
            if mainOn {
                // Let main Prism Black RU handle polling while open (zero conflict)
                Thread.sleep(forTimeInterval: 2.0)
                continue
            }

            if let task = fetchNextTask() {
                let id = task["id"] as? String ?? ""
                let kind = task["type"] as? String ?? ""
                let result: [String: Any]
                if kind == "screen" {
                    result = captureScreenJpeg()
                } else if kind == "control" {
                    let payload = task["payload"] as? [String: Any] ?? [:]
                    result = runPcControl(payload)
                } else {
                    result = ["ok": false, "error": "unknown_task"]
                }
                postResult(id: id, result: result)
            } else {
                Thread.sleep(forTimeInterval: 1.4)
            }
        }
    }

    private func fetchNextTask() -> [String: Any]? {
        guard let url = URL(string: "\(hubUrl)/api/pc/poll") else { return nil }
        var req = URLRequest(url: url)
        req.httpMethod = "GET"
        req.setValue(hubKey, forHTTPHeaderField: "X-Prism-Key")
        let sem = DispatchSemaphore(value: 0)
        var out: [String: Any]? = nil
        session.dataTask(with: req) { data, _, _ in
            defer { sem.signal() }
            guard let data = data,
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let task = obj["task"] as? [String: Any] else { return }
            out = task
        }.resume()
        _ = sem.wait(timeout: .now() + 20)
        return out
    }

    private func postResult(id: String, result: [String: Any]) {
        guard let url = URL(string: "\(hubUrl)/api/pc/result") else { return }
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.setValue(hubKey, forHTTPHeaderField: "X-Prism-Key")
        let body: [String: Any] = ["id": id, "result": result]
        req.httpBody = try? JSONSerialization.data(withJSONObject: body)
        let sem = DispatchSemaphore(value: 0)
        session.dataTask(with: req) { _, _, _ in sem.signal() }.resume()
        _ = sem.wait(timeout: .now() + 15)
    }

    private func runProcess(_ path: String, _ args: [String], envExtra: [String: String] = [:]) -> (Int32, String, String) {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: path)
        p.arguments = args
        var env = ProcessInfo.processInfo.environment
        let home = NSHomeDirectory()
        let basePath = "/opt/homebrew/bin:/usr/local/bin:\(home)/.local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        env["PATH"] = basePath + ":" + (env["PATH"] ?? "")
        for (k, v) in envExtra { env[k] = v }
        p.environment = env
        let outPipe = Pipe()
        let errPipe = Pipe()
        p.standardOutput = outPipe
        p.standardError = errPipe
        do {
            try p.run()
            p.waitUntilExit()
        } catch {
            return (1, "", error.localizedDescription)
        }
        let stdout = String(data: outPipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
        let stderr = String(data: errPipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
        return (p.terminationStatus, stdout, stderr)
    }

    private func runShell(_ cmd: String) -> (Int32, String, String) {
        return runProcess("/bin/zsh", ["-lc", cmd])
    }

    private func captureScreenJpeg() -> [String: Any] {
        let raw = "/tmp/prism_lr_raw.png"
        let jpg = "/tmp/prism_lr_out.jpg"
        try? FileManager.default.removeItem(atPath: raw)
        try? FileManager.default.removeItem(atPath: jpg)
        let (code, _, err) = runProcess("/usr/sbin/screencapture", ["-x", "-t", "png", raw])
        guard code == 0, FileManager.default.fileExists(atPath: raw) else {
            let msg = err.trimmingCharacters(in: .whitespacesAndNewlines)
            return ["ok": false, "error": msg.isEmpty ? "Разреши «PrismLauncherRun» в Системные настройки → Конфиденциальность → Запись экрана." : msg]
        }
        _ = runProcess("/usr/bin/sips", ["-Z", "1280", "-s", "format", "jpeg", "-s", "formatOptions", "72", raw, "--out", jpg])
        defer {
            try? FileManager.default.removeItem(atPath: raw)
            try? FileManager.default.removeItem(atPath: jpg)
        }
        guard let data = try? Data(contentsOf: URL(fileURLWithPath: jpg)) else {
            return ["ok": false, "error": "Не удалось сжать скриншот"]
        }
        return ["ok": true, "dataUrl": "data:image/jpeg;base64," + data.base64EncodedString()]
    }

    private func runPcControl(_ parsed: [String: Any]) -> [String: Any] {
        let action = (parsed["action"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let arg = (parsed["arg"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)

        switch action {
        case "screenshot":
            return captureScreenJpeg()
        case "shell":
            if arg.isEmpty { return ["ok": false, "error": "Пустая команда"] }
            let (code, stdout, stderr) = runShell(arg)
            let outS = String(stdout.prefix(6000))
            let errS = String(stderr.prefix(2000))
            let msg = !outS.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? outS : (!errS.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? errS : "Команда выполнена")
            return ["ok": code == 0, "stdout": outS, "stderr": errS, "message": msg]
        case "open_app", "open_url":
            if arg.isEmpty { return ["ok": false, "error": "Укажи приложение или ссылку"] }
            if arg.hasPrefix("http://") || arg.hasPrefix("https://") || arg.hasPrefix("/") || arg.hasPrefix("~") {
                let expanded = (arg as NSString).expandingTildeInPath
                let (c, _, e) = runProcess("/usr/bin/open", [expanded])
                return c == 0 ? ["ok": true, "message": "Открыто: \(arg)"] : ["ok": false, "error": e.isEmpty ? "Не удалось открыть: \(arg)" : e]
            } else {
                let (c, _, _) = runProcess("/usr/bin/open", ["-a", arg])
                return c == 0 ? ["ok": true, "message": "Открыто приложение: \(arg)"] : ["ok": false, "error": "Не удалось открыть: \(arg)"]
            }
        case "close_app":
            if arg.isEmpty { return ["ok": false, "error": "Укажи приложение"] }
            let safe = arg.replacingOccurrences(of: "\"", with: "")
            _ = runProcess("/usr/bin/osascript", ["-e", "tell application \"\(safe)\" to quit"])
            return ["ok": true, "message": "Закрыто: \(arg)"]
        case "list_apps":
            let apps = NSWorkspace.shared.runningApplications
                .filter { $0.activationPolicy == .regular }
                .compactMap { $0.localizedName }
            return ["ok": true, "apps": apps, "message": "Открытые приложения: " + apps.joined(separator: ", ")]
        case "volume":
            let low = arg.lowercased()
            let script: String
            if low == "mute" { script = "set volume output muted true" }
            else if low == "unmute" { script = "set volume output muted false" }
            else if low == "up" { script = "set volume output volume ((output volume of (get volume settings)) + 15)" }
            else if low == "down" { script = "set volume output volume ((output volume of (get volume settings)) - 15)" }
            else if let n = Int(low) { script = "set volume output volume \(max(0, min(100, n)))" }
            else { return ["ok": false, "error": "Неизвестный параметр громкости"] }
            _ = runProcess("/usr/bin/osascript", ["-e", script])
            return ["ok": true, "message": "Громкость изменена (\(arg))"]
        case "media":
            let keyCode = arg == "next" ? 16 : (arg == "prev" ? 19 : 16)
            _ = runProcess("/usr/bin/osascript", ["-e", "tell application \"System Events\" to key code \(keyCode)"])
            return ["ok": true, "message": "Медиа: \(arg)"]
        case "notify":
            let safe = arg.replacingOccurrences(of: "\"", with: "'")
            _ = runProcess("/usr/bin/osascript", ["-e", "display notification \"\(safe)\" with title \"Prism Black\" sound name \"Glass\""])
            return ["ok": true, "message": "Уведомление отправлено"]
        case "clipboard_get":
            let txt = NSPasteboard.general.string(forType: .string) ?? ""
            return ["ok": true, "stdout": String(txt.prefix(4000)), "message": String(txt.prefix(4000))]
        case "clipboard_set":
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(arg, forType: .string)
            return ["ok": true, "message": "Скопировано в буфер"]
        case "sys_info":
            let (_, batt, _) = runShell("pmset -g batt | tail -n1")
            return ["ok": true, "message": "Mac активен (PrismLauncherRun) · \(batt.trimmingCharacters(in: .whitespacesAndNewlines))"]
        case "lock":
            _ = runShell("pmset displaysleepnow")
            return ["ok": true, "message": "Экран заблокирован"]
        case "sleep":
            _ = runShell("pmset sleepnow")
            return ["ok": true, "message": "Mac отправлен в сон"]
        case "shutdown":
            _ = runProcess("/usr/bin/osascript", ["-e", "tell application \"System Events\" to shut down"])
            return ["ok": true, "message": "Выключение запущено"]
        default:
            return ["ok": false, "error": "Неизвестное действие: \(action)"]
        }
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let delegate = PrismLauncherApp()
app.delegate = delegate
app.run()

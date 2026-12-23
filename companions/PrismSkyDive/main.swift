import AppKit
import AVFoundation
import QuartzCore
import Speech

let prismDir: URL = {
    let d = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".prism-black")
    try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
    return d
}()
let cmdFile      = prismDir.appendingPathComponent("skydive-cmd.json")
let stateFile    = prismDir.appendingPathComponent("skydive-state.json")
let cursorFile   = prismDir.appendingPathComponent("skydive-cursor.json")
let settingsFile = prismDir.appendingPathComponent("skydive-settings.json")
let stopFlagFile = prismDir.appendingPathComponent("skydive.stop")
let pauseFlagFile = prismDir.appendingPathComponent("skydive.pause")

enum DiveState: String {
    case idle, listening, running, paused, done, error
}

// MARK: - Second Animated Cursor Overlay + Compact Visual Hint Pill
final class SkyDiveCursorView: NSView {
    var cursorPos: CGPoint = CGPoint(x: 400, y: 400)
    var targetPos: CGPoint = CGPoint(x: 400, y: 400)
    var active: Bool = false
    var rippleProgress: CGFloat = 1.0

    override var isFlipped: Bool { true }
    func triggerRipple() { rippleProgress = 0.0 }

    override func draw(_ dirtyRect: NSRect) {
        guard active, let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.saveGState()
        let x = cursorPos.x, y = cursorPos.y

        if rippleProgress < 1.0 {
            let r = 8.0 + rippleProgress * 32.0
            let alpha = max(0.0, (1.0 - rippleProgress) * 0.85)
            ctx.setStrokeColor(NSColor(calibratedRed: 0.55, green: 0.80, blue: 1.0, alpha: alpha).cgColor)
            ctx.setLineWidth(2.2)
            ctx.strokeEllipse(in: CGRect(x: x - r, y: y - r, width: r * 2, height: r * 2))
        }

        ctx.setShadow(offset: CGSize(width: 0, height: 3), blur: 14, color: NSColor(calibratedRed: 0.45, green: 0.74, blue: 1.0, alpha: 0.65).cgColor)

        let path = CGMutablePath()
        path.move(to: CGPoint(x: x, y: y))
        path.addLine(to: CGPoint(x: x, y: y + 22))
        path.addLine(to: CGPoint(x: x + 6.2, y: y + 16.4))
        path.addLine(to: CGPoint(x: x + 10.6, y: y + 24.5))
        path.addLine(to: CGPoint(x: x + 13.6, y: y + 22.8))
        path.addLine(to: CGPoint(x: x + 9.2, y: y + 14.8))
        path.addLine(to: CGPoint(x: x + 16.5, y: y + 14.8))
        path.closeSubpath()

        ctx.addPath(path)
        ctx.setFillColor(NSColor(calibratedWhite: 0.07, alpha: 0.94).cgColor)
        ctx.fillPath()
        ctx.addPath(path)
        ctx.setStrokeColor(NSColor(calibratedWhite: 1.0, alpha: 0.96).cgColor)
        ctx.setLineWidth(1.6)
        ctx.strokePath()

        ctx.restoreGState()
    }
}

final class SkyDiveCursorOverlay {
    private let window: NSWindow
    private let view: SkyDiveCursorView
    private var lastSeq: Int = -1
    private var lastCursorData: Data?
    private var lerpFactor: CGFloat = 0.36

    init() {
        let frame = NSScreen.main?.frame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
        window.isOpaque = false
        window.backgroundColor = .clear
        window.hasShadow = false
        window.ignoresMouseEvents = true
        window.level = .screenSaver
        window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]
        view = SkyDiveCursorView(frame: NSRect(origin: .zero, size: frame.size))
        window.contentView = view
        window.orderFrontRegardless()
        Timer.scheduledTimer(withTimeInterval: 1.0 / 60.0, repeats: true) { [weak self] _ in self?.tick() }
    }

    func setSpeed(_ speed: String) {
        switch speed {
        case "slow": lerpFactor = 0.14
        case "normal": lerpFactor = 0.28
        default: lerpFactor = 0.45
        }
    }

    func clear() {
        view.active = false
        view.needsDisplay = true
    }

    func pollFile() {
        guard let data = try? Data(contentsOf: cursorFile), data != lastCursorData,
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
        lastCursorData = data
        let visible = (obj["visible"] as? Bool) ?? false
        view.active = visible
        if !visible { view.needsDisplay = true; return }
        if let x = obj["x"] as? Double, let y = obj["y"] as? Double { view.targetPos = CGPoint(x: x, y: y) }
        if let seq = obj["seq"] as? Int, seq != lastSeq {
            lastSeq = seq
            if (obj["click"] as? Bool) == true { view.triggerRipple() }
        }
    }

    private func tick() {
        guard view.active else { return }
        let dx = view.targetPos.x - view.cursorPos.x
        let dy = view.targetPos.y - view.cursorPos.y
        if abs(dx) > 0.3 || abs(dy) > 0.3 {
            view.cursorPos.x += dx * lerpFactor
            view.cursorPos.y += dy * lerpFactor
            view.needsDisplay = true
        }
        if view.rippleProgress < 1.0 {
            view.rippleProgress = min(1.0, view.rippleProgress + 0.06)
            view.needsDisplay = true
        }
    }
}

// MARK: - PrismDive Floating 1-to-1 Skydive Pill (6 Clean States + Auto-Collapse)
final class DivePanel: NSPanel {
    override var canBecomeKey: Bool { true }
}

final class PrismDiveAppDelegate: NSObject, NSApplicationDelegate, NSTextFieldDelegate {
    private var panel: NSPanel!
    private var fxView: NSVisualEffectView!
    private var dotView: NSView!
    private var inputField: NSTextField!
    private var compactLabel: NSTextField!
    private var pauseBtn: NSButton!
    private var actionBtn: NSButton!
    private var cursorOverlay: SkyDiveCursorOverlay!

    private var speechRecognizer: SFSpeechRecognizer?
    private let audioEngine = AVAudioEngine()
    private var recRequest: SFSpeechAudioBufferRecognitionRequest?
    private var recTask: SFSpeechRecognitionTask?
    private var silenceTimer: Timer?
    private var resetTimer: Timer?

    private var uiState: DiveState = .idle
    private var lastEscTime: TimeInterval = 0
    private var voiceLocale = "ru-RU"
    private var lastStateSeq = -1
    private var lastStateData: Data?
    private var voiceGeneration = 0
    private var pendingSince: Date?
    private var submittedAt: Date?
    private var stopped = false
    private let fold = NSButton()

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        cursorOverlay = SkyDiveCursorOverlay()
        loadSettings()
        buildPill()
        setupGlobalHotkeys()
        Timer.scheduledTimer(withTimeInterval: 0.04, repeats: true) { [weak self] _ in
            guard let self = self else { return }
            self.pollState()
            if self.uiState == .running || self.uiState == .paused {
                self.cursorOverlay.pollFile()
            }
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        loadSettings()
        panel.makeKeyAndOrderFront(nil)
        if uiState == .idle { applyVisualState(.idle); panel.makeFirstResponder(inputField) }
        return true
    }

    private func loadSettings() {
        if let data = try? Data(contentsOf: settingsFile),
           let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            if let loc = obj["voice_lang"] as? String, !loc.isEmpty { voiceLocale = loc }
            if let spd = obj["cursor_speed"] as? String { cursorOverlay.setSpeed(spd) }
        }
        speechRecognizer = SFSpeechRecognizer(locale: Locale(identifier: voiceLocale))
    }

    private func buildPill() {
        let scr = NSScreen.main?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let w: CGFloat = 304, h: CGFloat = 46
        let rect = NSRect(x: scr.midX - w / 2, y: scr.maxY - h - 14, width: w, height: h)

        panel = DivePanel(contentRect: rect, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.hidesOnDeactivate = false
        panel.isOpaque = false
        panel.appearance = NSAppearance(named: .darkAqua)
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.level = .floating
        panel.isMovableByWindowBackground = true
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]

        fxView = NSVisualEffectView(frame: NSRect(x: 0, y: 0, width: w, height: h))
        fxView.material = .hudWindow
        fxView.blendingMode = .behindWindow
        fxView.state = .active
        fxView.wantsLayer = true
        fxView.layer?.cornerRadius = 23
        fxView.layer?.masksToBounds = true
        fxView.layer?.borderWidth = 1.0
        fxView.layer?.borderColor = NSColor(calibratedWhite: 1.0, alpha: 0.20).cgColor
        fxView.autoresizingMask = [.width, .height]

        dotView = NSView(frame: NSRect(x: 14, y: 18, width: 10, height: 10))
        dotView.wantsLayer = true
        dotView.layer?.cornerRadius = 5
        dotView.layer?.backgroundColor = NSColor(calibratedWhite: 1.0, alpha: 0.35).cgColor
        fxView.addSubview(dotView)

        inputField = NSTextField(frame: NSRect(x: 32, y: 12, width: w - 82, height: 22))
        inputField.placeholderString = "Что сделать на Mac?"
        inputField.isBezeled = false
        inputField.drawsBackground = false
        inputField.focusRingType = .none
        inputField.font = NSFont.systemFont(ofSize: 13.5, weight: .medium)
        inputField.textColor = .white
        inputField.delegate = self
        fxView.addSubview(inputField)

        compactLabel = NSTextField(labelWithString: "")
        compactLabel.frame = NSRect(x: 30, y: 11, width: 130, height: 18)
        compactLabel.font = NSFont.systemFont(ofSize: 12.5, weight: .medium)
        compactLabel.textColor = .white
        compactLabel.lineBreakMode = .byTruncatingTail
        compactLabel.isHidden = true
        fxView.addSubview(compactLabel)

        pauseBtn = NSButton(frame: NSRect(x: w - 76, y: 7, width: 30, height: 30))
        pauseBtn.isBordered = false
        pauseBtn.wantsLayer = true
        pauseBtn.layer?.cornerRadius = 15
        pauseBtn.layer?.backgroundColor = NSColor(calibratedWhite: 1.0, alpha: 0.10).cgColor
        pauseBtn.image = NSImage(systemSymbolName: "pause.fill", accessibilityDescription: "Пауза")
        pauseBtn.contentTintColor = .white
        pauseBtn.target = self
        pauseBtn.action = #selector(togglePause)
        pauseBtn.isHidden = true
        fxView.addSubview(pauseBtn)

        actionBtn = NSButton(frame: NSRect(x: w - 40, y: 7, width: 32, height: 32))
        actionBtn.isBordered = false
        actionBtn.wantsLayer = true
        actionBtn.layer?.cornerRadius = 16
        actionBtn.layer?.backgroundColor = NSColor(calibratedWhite: 1.0, alpha: 0.09).cgColor
        actionBtn.image = NSImage(systemSymbolName: "mic.fill", accessibilityDescription: "Голос")
        actionBtn.contentTintColor = .white
        actionBtn.target = self
        actionBtn.action = #selector(primaryAction)
        fxView.addSubview(actionBtn)

        fold.isBordered = false
        fold.target = self
        fold.action = #selector(toggleFold)
        fold.contentTintColor = .white
        fold.image = NSImage(systemSymbolName: "chevron.up", accessibilityDescription: "Свернуть")
        fold.toolTip = "Свернуть"
        fxView.addSubview(fold)
        panel.contentView = fxView
        applyVisualState(.idle)
        panel.orderFrontRegardless()
    }

    private func resizePill(width: CGFloat, height: CGFloat) {
        let cur = panel.frame
        let screen = panel.screen?.visibleFrame ?? NSScreen.main?.visibleFrame ?? cur
        let newX = max(screen.minX, min(cur.midX - width / 2, screen.maxX - width))
        let newY = max(screen.minY, min(cur.maxY - height, screen.maxY - height))
        NSAnimationContext.runAnimationGroup { ctx in
            ctx.duration = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion ? 0 : 0.13
            ctx.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            panel.animator().setFrame(NSRect(x: newX, y: newY, width: width, height: height), display: true)
        }
        fxView.layer?.cornerRadius = height / 2
        dotView.frame = NSRect(x: 14, y: (height - 10) / 2, width: 10, height: 10)
        fold.frame = NSRect(x: 24, y: (height - 28) / 2, width: 28, height: 28)
        inputField.frame = NSRect(x: 56, y: (height - 22) / 2, width: max(0, width - 104), height: 22)
        compactLabel.frame = NSRect(x: 30, y: (height - 18) / 2, width: max(0, width - 108), height: 18)
        pauseBtn.frame = NSRect(x: width - 72, y: (height - 28) / 2, width: 28, height: 28)
        pauseBtn.layer?.cornerRadius = 14
        actionBtn.frame = NSRect(x: width - 38, y: (height - 30) / 2, width: 30, height: 30)
        actionBtn.layer?.cornerRadius = 15
    }

    @objc private func toggleFold() {
        guard uiState == .idle else { return }
        if inputField.isHidden {
            applyVisualState(.idle)
            panel.makeKeyAndOrderFront(nil)
            panel.makeFirstResponder(inputField)
        } else {
            inputField.isHidden = true
            actionBtn.isHidden = true
            resizePill(width: 60, height: 32)
            fold.image = NSImage(systemSymbolName: "chevron.down", accessibilityDescription: "Развернуть")
            fold.toolTip = "Развернуть"
        }
    }

    func controlTextDidChange(_ obj: Notification) {
        guard uiState == .idle else { return }
        let empty = inputField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        actionBtn.image = NSImage(systemSymbolName: empty ? "mic.fill" : "arrow.up", accessibilityDescription: empty ? "Голос" : "Отправить")
        actionBtn.toolTip = empty ? "Голосовой ввод" : "Отправить ↵"
    }

    private func applyVisualState(_ st: DiveState, caption: String = "") {
        uiState = st
        if st != .running && st != .paused { cursorOverlay.clear() }
        actionBtn.isHidden = false
        fold.isHidden = st != .idle
        fold.image = NSImage(systemSymbolName: "chevron.up", accessibilityDescription: "Свернуть")
        fold.toolTip = "Свернуть"
        actionBtn.toolTip = st == .listening ? "Завершить диктовку" : (st == .running || st == .paused ? "Остановить" : "К вводу")
        pauseBtn.toolTip = st == .paused ? "Продолжить" : "Пауза"
        inputField.isEditable = st == .idle
        resetTimer?.invalidate()
        switch st {
        case .idle:
            resizePill(width: 368, height: 48)
            inputField.isHidden = false
            inputField.placeholderString = "Что сделать на Mac?"
            compactLabel.isHidden = true
            pauseBtn.isHidden = true
            dotView.layer?.backgroundColor = NSColor(calibratedWhite: 1.0, alpha: 0.32).cgColor
            actionBtn.layer?.backgroundColor = NSColor(calibratedWhite: 1.0, alpha: 0.09).cgColor
            actionBtn.image = NSImage(systemSymbolName: "mic.fill", accessibilityDescription: "Голос")
            controlTextDidChange(Notification(name: NSControl.textDidChangeNotification))
        case .listening:
            resizePill(width: 320, height: 46)
            inputField.isHidden = false
            inputField.placeholderString = "Слушаю…"
            compactLabel.isHidden = true
            pauseBtn.isHidden = true
            dotView.layer?.backgroundColor = NSColor(calibratedRed: 0.28, green: 0.60, blue: 1.0, alpha: 1.0).cgColor
            actionBtn.layer?.backgroundColor = NSColor(calibratedRed: 0.23, green: 0.48, blue: 1.0, alpha: 0.90).cgColor
            actionBtn.image = NSImage(systemSymbolName: "waveform", accessibilityDescription: "Слушаю")
        case .running:
            resizePill(width: 238, height: 38)
            inputField.isHidden = true
            compactLabel.isHidden = false
            compactLabel.stringValue = "Выполняю…"
            pauseBtn.isHidden = false
            pauseBtn.image = NSImage(systemSymbolName: "pause.fill", accessibilityDescription: "Пауза")
            dotView.layer?.backgroundColor = NSColor(calibratedRed: 0.22, green: 0.82, blue: 0.56, alpha: 1.0).cgColor
            actionBtn.layer?.backgroundColor = NSColor(calibratedRed: 0.92, green: 0.28, blue: 0.32, alpha: 0.88).cgColor
            actionBtn.image = NSImage(systemSymbolName: "stop.fill", accessibilityDescription: "Стоп")
        case .paused:
            resizePill(width: 238, height: 38)
            inputField.isHidden = true
            compactLabel.isHidden = false
            compactLabel.stringValue = "Пауза"
            pauseBtn.isHidden = false
            pauseBtn.image = NSImage(systemSymbolName: "play.fill", accessibilityDescription: "Продолжить")
            dotView.layer?.backgroundColor = NSColor(calibratedRed: 0.98, green: 0.72, blue: 0.20, alpha: 1.0).cgColor
            actionBtn.layer?.backgroundColor = NSColor(calibratedRed: 0.92, green: 0.28, blue: 0.32, alpha: 0.88).cgColor
            actionBtn.image = NSImage(systemSymbolName: "stop.fill", accessibilityDescription: "Стоп")
        case .done:
            resizePill(width: 220, height: 38)
            inputField.isHidden = true
            compactLabel.isHidden = false
            compactLabel.stringValue = "Готово"
            pauseBtn.isHidden = true
            dotView.layer?.backgroundColor = NSColor(calibratedRed: 0.22, green: 0.85, blue: 0.52, alpha: 1.0).cgColor
            actionBtn.layer?.backgroundColor = NSColor(calibratedWhite: 1.0, alpha: 0.10).cgColor
            actionBtn.image = NSImage(systemSymbolName: "checkmark", accessibilityDescription: "Готово")
            resetTimer = Timer.scheduledTimer(withTimeInterval: 2.0, repeats: false) { [weak self] _ in
                self?.inputField.stringValue = ""
                self?.applyVisualState(.idle)
            }
        case .error:
            resizePill(width: 276, height: 40)
            inputField.isHidden = true
            compactLabel.isHidden = false
            compactLabel.stringValue = caption.isEmpty ? "Не удалось выполнить" : String(caption.prefix(27))
            pauseBtn.isHidden = true
            dotView.layer?.backgroundColor = NSColor(calibratedRed: 0.96, green: 0.34, blue: 0.38, alpha: 1.0).cgColor
            actionBtn.layer?.backgroundColor = NSColor(calibratedWhite: 1.0, alpha: 0.10).cgColor
            actionBtn.image = NSImage(systemSymbolName: "xmark", accessibilityDescription: "Закрыть")
            resetTimer = Timer.scheduledTimer(withTimeInterval: 3.5, repeats: false) { [weak self] _ in
                self?.applyVisualState(.idle)
            }
        }
    }

    private func setupGlobalHotkeys() {
        NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] ev in
            guard let self = self else { return }
            if ev.keyCode == 53 {
                let now = Date().timeIntervalSince1970
                if now - self.lastEscTime <= 0.45 {
                    self.lastEscTime = 0
                    DispatchQueue.main.async { self.sendStop() }
                } else {
                    self.lastEscTime = now
                }
                return
            }
            if ev.keyCode == 49 && ev.modifierFlags.contains(.control) {
                DispatchQueue.main.async {
                    if self.panel.isVisible && NSApp.isActive {
                        self.panel.orderOut(nil)
                    } else {
                        self.panel.makeKeyAndOrderFront(nil)
                        NSApp.activate(ignoringOtherApps: true)
                        if self.uiState == .idle { self.applyVisualState(.idle); self.panel.makeFirstResponder(self.inputField) }
                    }
                }
            }
        }
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        if commandSelector == #selector(NSResponder.insertNewline(_:)) {
            let txt = inputField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
            if !txt.isEmpty { dispatchTask(txt) }
            return true
        }
        return false
    }

    @objc private func togglePause() {
        if uiState == .running {
            try? "pause".write(to: pauseFlagFile, atomically: true, encoding: .utf8)
            applyVisualState(.paused)
        } else if uiState == .paused {
            try? FileManager.default.removeItem(at: pauseFlagFile)
            applyVisualState(.running, caption: "Продолжаю…")
        }
    }

    @objc private func primaryAction() {
        switch uiState {
        case .running, .paused: sendStop()
        case .listening: stopVoice(autoRun: true)
        case .done, .error: applyVisualState(.idle)
        case .idle:
            let text = inputField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
            if text.isEmpty { startVoice() } else { dispatchTask(text) }
        }
    }

    private func startVoice() {
        loadSettings()
        voiceGeneration += 1
        let generation = voiceGeneration
        SFSpeechRecognizer.requestAuthorization { [weak self] status in
            DispatchQueue.main.async {
                guard let self = self else { return }
                guard self.voiceGeneration == generation, self.uiState == .idle else { return }
                if status == .authorized {
                    AVCaptureDevice.requestAccess(for: .audio) { allowed in
                        DispatchQueue.main.async {
                            guard self.voiceGeneration == generation, self.uiState == .idle else { return }
                            if allowed { self.beginAudioCapture() }
                            else { self.applyVisualState(.error, caption: "Нет доступа к микрофону") }
                        }
                    }
                }
                else { self.applyVisualState(.error, caption: "Разреши микрофон и речь") }
            }
        }
    }

    private func beginAudioCapture() {
        recTask?.cancel(); recTask = nil
        guard speechRecognizer?.isAvailable == true else { applyVisualState(.error, caption: "Диктовка недоступна"); return }
        let generation = voiceGeneration
        let req = SFSpeechAudioBufferRecognitionRequest()
        req.shouldReportPartialResults = true
        if #available(macOS 13.0, *) { req.addsPunctuation = true }
        recRequest = req
        let node = audioEngine.inputNode
        let fmt = node.outputFormat(forBus: 0)
        guard fmt.sampleRate > 0, fmt.channelCount > 0 else { applyVisualState(.error, caption: "Нет микрофона"); return }
        node.installTap(onBus: 0, bufferSize: 1024, format: fmt) { buffer, _ in req.append(buffer) }
        audioEngine.prepare()
        do { try audioEngine.start() } catch { node.removeTap(onBus: 0); applyVisualState(.error, caption: "Нет доступа к микрофону"); return }
        applyVisualState(.listening)

        recTask = speechRecognizer?.recognitionTask(with: req) { [weak self] result, err in
            guard let self = self else { return }
            if let r = result {
                let text = r.bestTranscription.formattedString
                DispatchQueue.main.async {
                    guard generation == self.voiceGeneration else { return }
                    self.inputField.stringValue = text
                    self.silenceTimer?.invalidate()
                    self.silenceTimer = Timer.scheduledTimer(withTimeInterval: 0.75, repeats: false) { _ in
                        self.stopVoice(autoRun: true)
                    }
                }
                if r.isFinal { DispatchQueue.main.async { guard generation == self.voiceGeneration else { return }; self.stopVoice(autoRun: true) } }
            }
            if err != nil { DispatchQueue.main.async { guard generation == self.voiceGeneration else { return }; self.stopVoice(autoRun: false); self.applyVisualState(.error, caption: "Не удалось распознать") } }
        }
    }

    private func stopVoice(autoRun: Bool) {
        guard uiState == .listening else { return }
        voiceGeneration += 1
        silenceTimer?.invalidate(); silenceTimer = nil
        if audioEngine.isRunning { audioEngine.stop(); audioEngine.inputNode.removeTap(onBus: 0) }
        recRequest?.endAudio(); recRequest = nil
        recTask?.cancel(); recTask = nil
        let txt = inputField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if autoRun && !txt.isEmpty { dispatchTask(txt) } else { applyVisualState(.idle) }
    }

    private func dispatchTask(_ task: String) {
        guard uiState == .idle || uiState == .listening else { return }
        voiceGeneration += 1
        stopped = false
        let timestamp = Date()
        submittedAt = timestamp
        pendingSince = submittedAt
        try? FileManager.default.removeItem(at: stopFlagFile)
        try? FileManager.default.removeItem(at: pauseFlagFile)
        let payload: [String: Any] = ["action": "start", "task": task, "ts": timestamp.timeIntervalSince1970]
        if let data = try? JSONSerialization.data(withJSONObject: payload) {
            do { try data.write(to: cmdFile, options: .atomic) }
            catch { pendingSince = nil; applyVisualState(.error, caption: "Ошибка отправки"); return }
        }
        applyVisualState(.running, caption: "Запуск…")
    }

    private func sendStop() {
        if uiState == .listening { stopVoice(autoRun: false); return }
        stopped = true
        pendingSince = nil
        try? FileManager.default.removeItem(at: cmdFile)
        try? FileManager.default.removeItem(at: pauseFlagFile)
        try? "stop".write(to: stopFlagFile, atomically: true, encoding: .utf8)
        applyVisualState(.idle)
    }

    private func pollState() {
        if let since = pendingSince, let data = try? Data(contentsOf: prismDir.appendingPathComponent("skydive-rejected.json")),
           let rejection = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let ts = rejection["ts"] as? Double, abs(ts - since.timeIntervalSince1970) < 0.001 {
            pendingSince = nil
            let reason = (rejection["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            applyVisualState(.error, caption: (reason?.isEmpty == false ? reason! : "Команда не принята"))
            return
        }
        if let since = pendingSince, Date().timeIntervalSince(since) > 8 {
            sendStop()
            applyVisualState(.error, caption: "Откройте Prism")
            return
        }
        guard let data = try? Data(contentsOf: stateFile), data != lastStateData,
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
        lastStateData = data
        let seq = (obj["seq"] as? Int) ?? 0

        if lastStateSeq == -1 && submittedAt == nil && obj["running"] as? Bool != true {
            lastStateSeq = seq
            return
        }
        lastStateSeq = seq
        let stRaw = (obj["state"] as? String) ?? "idle"
        guard !stopped, uiState != .listening else { return }
        if let submitted = submittedAt, let stamp = obj["submitted_at"] as? Double, stamp > 0, abs(submitted.timeIntervalSince1970 - stamp) > 0.001 { return }
        pendingSince = nil
        let reason = stRaw == "error" ? "Не удалось выполнить" : ""
        if let st = DiveState(rawValue: stRaw), st != .listening {
            if st == .idle && (uiState == .done || uiState == .error) { return }
            if st == .running && FileManager.default.fileExists(atPath: pauseFlagFile.path) { return }
            if st == .done { inputField.stringValue = "" }
            if st != uiState { applyVisualState(st, caption: reason) }
        }
    }
}

let app = NSApplication.shared
let delegate = PrismDiveAppDelegate()
app.delegate = delegate
app.run()

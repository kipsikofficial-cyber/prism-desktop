// Резервный слой 2 управления ПК (зрение экрана, курсор и клавиатура) для macOS и Windows.
// Вызывается только после явного подтверждения пользователя, если задачу нельзя решить командой (Слой 1).
// Без сторонних нативных C-зависимостей; поддерживает аварийную остановку (abort-флаг + угол экрана 0,0).
use crate::policy::{validate_coords, validate_hotkey, validate_type_text};
use serde_json::{json, Value};
use std::fs;
use std::process::Command as StdCommand;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static ABORT_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn abort_agent() -> Value {
    ABORT_REQUESTED.store(true, Ordering::SeqCst);
    json!({ "aborted": true })
}

pub fn reset_abort() {
    ABORT_REQUESTED.store(false, Ordering::SeqCst);
}

fn check_abort_only() -> Result<(), String> {
    if ABORT_REQUESTED.load(Ordering::SeqCst) {
        return Err("Агент остановлен пользователем".to_string());
    }
    Ok(())
}

fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 0x3f) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 0x3f) as usize] as char } else { '=' });
    }
    out
}

fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w, h);
    }
    (0, 0)
}

#[cfg(target_os = "macos")]
fn run_jxa(script: &str, envs: &[(&str, &str)]) -> Result<String, String> {
    let mut cmd = StdCommand::new("osascript");
    cmd.args(["-l", "JavaScript", "-e", script]);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().map_err(|e| format!("Ошибка запуска osascript: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Не удалось выполнить действие macOS (проверь права «Универсальный доступ»)".to_string()
        } else {
            format!("macOS GUI: {err}")
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(target_os = "windows")]
fn run_ps(script: &str, envs: &[(&str, &str)]) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = StdCommand::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script]);
    cmd.creation_flags(0x0800_0000);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().map_err(|e| format!("Ошибка запуска PowerShell: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Не удалось выполнить GUI-действие Windows".to_string()
        } else {
            format!("Windows GUI: {err}")
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn check_permissions() -> Value {
    #[cfg(target_os = "macos")]
    {
        let trusted = run_jxa("ObjC.import('ApplicationServices'); $.AXIsProcessTrusted() ? '1' : '0';", &[])
            .map(|s| s == "1")
            .unwrap_or(false);
        json!({
            "os": "macos",
            "supported": true,
            "accessibility_granted": trusted,
            "hint": if trusted {
                "Универсальный доступ выдан — курсор и клавиатура готовы (используются только если команда не сработает)."
            } else {
                "Выдай Prism Black RU разрешение в Системные настройки → Конфиденциальность и безопасность → Универсальный доступ (и Запись экрана для скриншотов)."
            }
        })
    }
    #[cfg(target_os = "windows")]
    {
        json!({
            "os": "windows",
            "supported": true,
            "accessibility_granted": true,
            "hint": "Управление курсором и скриншотами доступно через Win32 API (для окон с правами администратора нужен запуск от имени администратора)."
        })
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        json!({
            "os": std::env::consts::OS,
            "supported": false,
            "accessibility_granted": false,
            "hint": "Резервный слой курсора поддерживает macOS и Windows."
        })
    }
}

pub fn open_permission_settings(kind: &str) -> Result<Value, String> {
    #[cfg(target_os = "macos")]
    {
        let uri = match kind {
            "screen" => "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
            "microphone" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
            "speech" => "x-apple.systempreferences:com.apple.preference.security?Privacy_SpeechRecognition",
            _ => "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
        };
        let st = StdCommand::new("open").arg(uri).status().map_err(|e| e.to_string())?;
        if !st.success() {
            return Err("Не удалось открыть Системные настройки macOS".to_string());
        }
        return Ok(json!({ "opened": uri }));
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let uri = match kind {
            "screen" => "ms-settings:privacy",
            "microphone" => "ms-settings:privacy-microphone",
            "speech" => "ms-settings:privacy-speech",
            _ => "ms-settings:easeofaccess-mouse",
        };
        let mut cmd = StdCommand::new("powershell.exe");
        cmd.env("PRISM_SET_URI", uri);
        cmd.args(["-NoProfile", "-Command", "Start-Process -FilePath $env:PRISM_SET_URI"]);
        cmd.creation_flags(0x0800_0000);
        let _ = cmd.status().map_err(|e| e.to_string())?;
        return Ok(json!({ "opened": uri }));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = kind;
        Err("Открытие системных прав доступно на macOS и Windows".to_string())
    }
}

pub fn capture_screen() -> Result<Value, String> {
    reset_abort();
    check_abort_only()?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let raw_path = std::env::temp_dir().join(format!("prism_cap_{stamp}.png"));
    let scaled_path = std::env::temp_dir().join(format!("prism_cap_{stamp}_s.png"));

    #[cfg(target_os = "macos")]
    let (screen_w, screen_h, bytes) = {
        let raw_str = raw_path.to_string_lossy().to_string();
        let st = StdCommand::new("screencapture")
            .args(["-x", "-t", "png", &raw_str])
            .status()
            .map_err(|e| format!("Ошибка screencapture: {e}"))?;
        if !st.success() || !raw_path.exists() {
            let _ = fs::remove_file(&raw_path);
            return Err("Не удалось сделать скриншот — проверь разрешение «Запись экрана» в настройках macOS".to_string());
        }
        let dims_raw = run_jxa(
            "ObjC.import('CoreGraphics'); const b = $.CGDisplayBounds($.CGMainDisplayID()); Math.round(b.size.width) + 'x' + Math.round(b.size.height);",
            &[],
        )
        .unwrap_or_else(|_| "1440x900".to_string());
        let (sw, sh) = dims_raw
            .split_once('x')
            .and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?)))
            .unwrap_or((1440, 900));

        let orig = fs::read(&raw_path).map_err(|e| e.to_string())?;
        let (ow, _) = png_dimensions(&orig);
        let final_bytes = if ow > 1280 {
            let scaled_str = scaled_path.to_string_lossy().to_string();
            let ok = StdCommand::new("sips")
                .args(["--resampleWidth", "1280", &raw_str, "--out", &scaled_str])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if ok && scaled_path.exists() {
                fs::read(&scaled_path).unwrap_or(orig)
            } else {
                orig
            }
        } else {
            orig
        };
        let _ = fs::remove_file(&raw_path);
        let _ = fs::remove_file(&scaled_path);
        (sw, sh, final_bytes)
    };

    #[cfg(target_os = "windows")]
    let (screen_w, screen_h, bytes) = {
        let _ = &scaled_path;
        let out_str = raw_path.to_string_lossy().to_string();
        let ps = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
$g.Dispose()
if ($b.Width -gt 1280) {
  $nh = [int][Math]::Round($b.Height * (1280.0 / $b.Width))
  $small = New-Object System.Drawing.Bitmap 1280, $nh
  $sg = [System.Drawing.Graphics]::FromImage($small)
  $sg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $sg.DrawImage($bmp, 0, 0, 1280, $nh)
  $sg.Dispose()
  $bmp.Dispose()
  $small.Save($env:PRISM_CAP_OUT, [System.Drawing.Imaging.ImageFormat]::Png)
  $small.Dispose()
} else {
  $bmp.Save($env:PRISM_CAP_OUT, [System.Drawing.Imaging.ImageFormat]::Png)
  $bmp.Dispose()
}
Write-Output "$($b.Width)x$($b.Height)"
"#;
        let dims_raw = run_ps(ps, &[("PRISM_CAP_OUT", &out_str)])?;
        let (sw, sh) = dims_raw
            .lines()
            .last()
            .and_then(|l| l.trim().split_once('x'))
            .and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?)))
            .unwrap_or((1920, 1080));
        let data = fs::read(&raw_path).map_err(|e| format!("Не найден файл скриншота: {e}"))?;
        let _ = fs::remove_file(&raw_path);
        (sw, sh, data)
    };

    #[cfg(all(unix, not(target_os = "macos")))]
    let (screen_w, screen_h, bytes): (u32, u32, Vec<u8>) = {
        let _ = (&raw_path, &scaled_path);
        return Err("Захват экрана поддерживается на macOS и Windows".to_string());
    };

    let (img_w, img_h) = png_dimensions(&bytes);
    let b64 = b64_encode(&bytes);
    Ok(json!({
        "mime": "image/png",
        "image_base64": b64,
        "screen_width": screen_w,
        "screen_height": screen_h,
        "image_width": img_w,
        "image_height": img_h,
        "bytes": bytes.len(),
        "stdout": format!("Скриншот получен: экран {}×{} (превью {}×{}, {} КБ)", screen_w, screen_h, img_w, img_h, bytes.len() / 1024),
        "stderr": "",
        "status": 0
    }))
}

pub fn cursor_move(x: i32, y: i32, smooth: bool) -> Result<Value, String> {
    reset_abort();
    let dec = validate_coords(x, y);
    if !dec.allowed {
        return Err(dec.reason);
    }
    check_abort_only()?;
    let xs = x.to_string();
    let ys = y.to_string();
    let steps = if smooth { "10" } else { "1" };

    #[cfg(target_os = "macos")]
    {
        let script = r#"
ObjC.import('CoreGraphics');
const env = $.NSProcessInfo.processInfo.environment;
const tx = parseInt(ObjC.unwrap(env.objectForKey('PRISM_X')), 10);
const ty = parseInt(ObjC.unwrap(env.objectForKey('PRISM_Y')), 10);
const steps = Math.max(1, parseInt(ObjC.unwrap(env.objectForKey('PRISM_STEPS')), 10));
const bounds = $.CGDisplayBounds($.CGMainDisplayID());
const cx = Math.max(0, Math.min(tx, Math.round(bounds.size.width) - 1));
const cy = Math.max(0, Math.min(ty, Math.round(bounds.size.height) - 1));
const curEv = $.CGEventCreate(null);
const start = $.CGEventGetLocation(curEv);
if (start.x <= 4 && start.y <= 4) { throw new Error('FAILSAFE_CORNER'); }
for (let i = 1; i <= steps; i++) {
  const probe = $.CGEventGetLocation($.CGEventCreate(null));
  if (i > 1 && probe.x <= 4 && probe.y <= 4) { throw new Error('FAILSAFE_CORNER'); }
  const t = i / steps;
  const e = t < 0.5 ? 2 * t * t : 1 - Math.pow(-2 * t + 2, 2) / 2;
  const nx = Math.round(start.x + (cx - start.x) * e);
  const ny = Math.round(start.y + (cy - start.y) * e);
  const ev = $.CGEventCreateMouseEvent(null, $.kCGEventMouseMoved, { x: nx, y: ny }, $.kCGMouseButtonLeft);
  $.CGEventPost($.kCGHIDEventTap, ev);
  if (steps > 1) delay(0.012);
}
cx + ',' + cy;
"#;
        run_jxa(script, &[("PRISM_X", &xs), ("PRISM_Y", &ys), ("PRISM_STEPS", steps)])
            .map_err(map_failsafe)?;
    }

    #[cfg(target_os = "windows")]
    {
        let ps = r#"
Add-Type @"
using System.Runtime.InteropServices;
public struct PT { public int X; public int Y; }
public static class WinMouse {
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out PT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
}
"@
$tx = [int]$env:PRISM_X; $ty = [int]$env:PRISM_Y; $steps = [Math]::Max(1, [int]$env:PRISM_STEPS)
$p = New-Object PT; [void][WinMouse]::GetCursorPos([ref]$p)
if ($p.X -le 4 -and $p.Y -le 4) { throw "FAILSAFE_CORNER" }
$sx = $p.X; $sy = $p.Y
for ($i = 1; $i -le $steps; $i++) {
  $cur = New-Object PT; [void][WinMouse]::GetCursorPos([ref]$cur)
  if ($i -gt 1 -and $cur.X -le 4 -and $cur.Y -le 4) { throw "FAILSAFE_CORNER" }
  $t = $i / [double]$steps
  $nx = [int][Math]::Round($sx + ($tx - $sx) * $t)
  $ny = [int][Math]::Round($sy + ($ty - $sy) * $t)
  [void][WinMouse]::SetCursorPos($nx, $ny)
  if ($steps -gt 1) { Start-Sleep -Milliseconds 12 }
}
"#;
        run_ps(ps, &[("PRISM_X", &xs), ("PRISM_Y", &ys), ("PRISM_STEPS", steps)])
            .map_err(map_failsafe)?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = (xs, ys, steps);
        return Err("Управление курсором поддерживается на macOS и Windows".to_string());
    }

    Ok(json!({ "stdout": format!("Курсор перемещён в ({x}, {y})"), "stderr": "", "status": 0 }))
}

pub fn cursor_click(x: i32, y: i32, button: &str, clicks: u8) -> Result<Value, String> {
    let btn = match button.trim().to_lowercase().as_str() {
        "right" | "r" => "right",
        "middle" | "m" => "middle",
        _ => "left",
    };
    let count = clicks.clamp(1, 2);
    cursor_move(x, y, true)?;
    check_abort_only()?;
    let xs = x.to_string();
    let ys = y.to_string();
    let cs = count.to_string();

    #[cfg(target_os = "macos")]
    {
        let script = r#"
ObjC.import('CoreGraphics');
const env = $.NSProcessInfo.processInfo.environment;
const tx = parseInt(ObjC.unwrap(env.objectForKey('PRISM_X')), 10);
const ty = parseInt(ObjC.unwrap(env.objectForKey('PRISM_Y')), 10);
const btn = ObjC.unwrap(env.objectForKey('PRISM_BTN'));
const clicks = parseInt(ObjC.unwrap(env.objectForKey('PRISM_CLICKS')), 10);
const probe = $.CGEventGetLocation($.CGEventCreate(null));
if (probe.x <= 4 && probe.y <= 4) { throw new Error('FAILSAFE_CORNER'); }
const downType = btn === 'right' ? $.kCGEventRightMouseDown : btn === 'middle' ? $.kCGEventOtherMouseDown : $.kCGEventLeftMouseDown;
const upType = btn === 'right' ? $.kCGEventRightMouseUp : btn === 'middle' ? $.kCGEventOtherMouseUp : $.kCGEventLeftMouseUp;
const btnCode = btn === 'right' ? $.kCGMouseButtonRight : btn === 'middle' ? $.kCGMouseButtonCenter : $.kCGMouseButtonLeft;
for (let i = 1; i <= clicks; i++) {
  const down = $.CGEventCreateMouseEvent(null, downType, { x: tx, y: ty }, btnCode);
  $.CGEventSetIntegerValueField(down, $.kCGMouseEventClickState, i);
  const up = $.CGEventCreateMouseEvent(null, upType, { x: tx, y: ty }, btnCode);
  $.CGEventSetIntegerValueField(up, $.kCGMouseEventClickState, i);
  $.CGEventPost($.kCGHIDEventTap, down);
  delay(0.025);
  $.CGEventPost($.kCGHIDEventTap, up);
  if (i < clicks) delay(0.055);
}
"#;
        run_jxa(script, &[("PRISM_X", &xs), ("PRISM_Y", &ys), ("PRISM_BTN", btn), ("PRISM_CLICKS", &cs)])
            .map_err(map_failsafe)?;
    }

    #[cfg(target_os = "windows")]
    {
        let ps = r#"
Add-Type @"
using System.Runtime.InteropServices;
public struct PTC { public int X; public int Y; }
public static class WinClick {
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out PTC p);
  [DllImport("user32.dll")] public static extern void mouse_event(uint dwFlags, int dx, int dy, uint dwData, System.UIntPtr dwExtraInfo);
}
"@
$p = New-Object PTC; [void][WinClick]::GetCursorPos([ref]$p)
if ($p.X -le 4 -and $p.Y -le 4) { throw "FAILSAFE_CORNER" }
$btn = $env:PRISM_BTN; $clicks = [int]$env:PRISM_CLICKS
$df = if ($btn -eq 'right') { 0x0008 } elseif ($btn -eq 'middle') { 0x0020 } else { 0x0002 }
$uf = if ($btn -eq 'right') { 0x0010 } elseif ($btn -eq 'middle') { 0x0040 } else { 0x0004 }
for ($i = 0; $i -lt $clicks; $i++) {
  [WinClick]::mouse_event($df, 0, 0, 0, [System.UIntPtr]::Zero)
  Start-Sleep -Milliseconds 25
  [WinClick]::mouse_event($uf, 0, 0, 0, [System.UIntPtr]::Zero)
  if ($i + 1 -lt $clicks) { Start-Sleep -Milliseconds 55 }
}
"#;
        run_ps(ps, &[("PRISM_BTN", btn), ("PRISM_CLICKS", &cs)]).map_err(map_failsafe)?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = (xs, ys, cs);
        return Err("Управление курсором поддерживается на macOS и Windows".to_string());
    }

    Ok(json!({ "stdout": format!("Клик ({btn}, ×{count}) в точке ({x}, {y})"), "stderr": "", "status": 0 }))
}

pub fn cursor_drag(x1: i32, y1: i32, x2: i32, y2: i32, duration_ms: u64) -> Result<Value, String> {
    cursor_move(x1, y1, false)?;
    check_abort_only()?;
    let dur = duration_ms.clamp(80, 2500);
    let x1s = x1.to_string();
    let y1s = y1.to_string();
    let x2s = x2.to_string();
    let y2s = y2.to_string();
    let durs = dur.to_string();

    #[cfg(target_os = "macos")]
    {
        let script = r#"
ObjC.import('CoreGraphics');
const env = $.NSProcessInfo.processInfo.environment;
const x1 = parseInt(ObjC.unwrap(env.objectForKey('PRISM_X1')), 10);
const y1 = parseInt(ObjC.unwrap(env.objectForKey('PRISM_Y1')), 10);
const x2 = parseInt(ObjC.unwrap(env.objectForKey('PRISM_X2')), 10);
const y2 = parseInt(ObjC.unwrap(env.objectForKey('PRISM_Y2')), 10);
const durMs = Math.max(80, parseInt(ObjC.unwrap(env.objectForKey('PRISM_DUR')), 10) || 220);
const probe = $.CGEventGetLocation($.CGEventCreate(null));
if (probe.x <= 4 && probe.y <= 4) { throw new Error('FAILSAFE_CORNER'); }
const down = $.CGEventCreateMouseEvent(null, $.kCGEventLeftMouseDown, { x: x1, y: y1 }, $.kCGMouseButtonLeft);
$.CGEventPost($.kCGHIDEventTap, down);
delay(0.03);
const steps = Math.max(6, Math.min(28, Math.round(durMs / 18)));
const stepDelay = (durMs / 1000.0) / steps;
for (let i = 1; i <= steps; i++) {
  const t = i / steps;
  const cx = Math.round(x1 + (x2 - x1) * t);
  const cy = Math.round(y1 + (y2 - y1) * t);
  const drag = $.CGEventCreateMouseEvent(null, $.kCGEventLeftMouseDragged, { x: cx, y: cy }, $.kCGMouseButtonLeft);
  $.CGEventPost($.kCGHIDEventTap, drag);
  delay(stepDelay);
}
const up = $.CGEventCreateMouseEvent(null, $.kCGEventLeftMouseUp, { x: x2, y: y2 }, $.kCGMouseButtonLeft);
$.CGEventPost($.kCGHIDEventTap, up);
"#;
        run_jxa(script, &[("PRISM_X1", &x1s), ("PRISM_Y1", &y1s), ("PRISM_X2", &x2s), ("PRISM_Y2", &y2s), ("PRISM_DUR", &durs)])
            .map_err(map_failsafe)?;
    }

    #[cfg(target_os = "windows")]
    {
        let ps = r#"
Add-Type @"
using System.Runtime.InteropServices;
public struct PTD { public int X; public int Y; }
public static class WinDrag {
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out PTD p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint dwFlags, int dx, int dy, uint dwData, System.UIntPtr dwExtraInfo);
}
"@
$p = New-Object PTD; [void][WinDrag]::GetCursorPos([ref]$p)
if ($p.X -le 4 -and $p.Y -le 4) { throw "FAILSAFE_CORNER" }
$x1 = [int]$env:PRISM_X1; $y1 = [int]$env:PRISM_Y1; $x2 = [int]$env:PRISM_X2; $y2 = [int]$env:PRISM_Y2
$dur = [Math]::Max(80, [int]$env:PRISM_DUR)
[void][WinDrag]::SetCursorPos($x1, $y1)
[WinDrag]::mouse_event(0x0002, 0, 0, 0, [System.UIntPtr]::Zero)
Start-Sleep -Milliseconds 30
$steps = [Math]::Max(6, [Math]::Min(24, [int]($dur / 18)))
$sd = [Math]::Max(8, [int]($dur / $steps))
for ($i = 1; $i -le $steps; $i++) {
  $cx = [int]($x1 + ($x2 - $x1) * ($i / $steps))
  $cy = [int]($y1 + ($y2 - $y1) * ($i / $steps))
  [void][WinDrag]::SetCursorPos($cx, $cy)
  Start-Sleep -Milliseconds $sd
}
[WinDrag]::mouse_event(0x0004, 0, 0, 0, [System.UIntPtr]::Zero)
"#;
        run_ps(ps, &[("PRISM_X1", &x1s), ("PRISM_Y1", &y1s), ("PRISM_X2", &x2s), ("PRISM_Y2", &y2s), ("PRISM_DUR", &durs)])
            .map_err(map_failsafe)?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = (x1s, y1s, x2s, y2s, durs);
        return Err("Перетаскивание поддерживается на macOS и Windows".to_string());
    }

    Ok(json!({ "stdout": format!("Перетаскивание ({x1},{y1}) -> ({x2},{y2})"), "stderr": "", "status": 0 }))
}

pub fn cursor_hold(x: i32, y: i32, duration_ms: u64) -> Result<Value, String> {
    cursor_move(x, y, false)?;
    check_abort_only()?;
    let dur = duration_ms.clamp(100, 6000);
    let xs = x.to_string();
    let ys = y.to_string();
    let durs = dur.to_string();

    #[cfg(target_os = "macos")]
    {
        let script = r#"
ObjC.import('CoreGraphics');
const env = $.NSProcessInfo.processInfo.environment;
const tx = parseInt(ObjC.unwrap(env.objectForKey('PRISM_X')), 10);
const ty = parseInt(ObjC.unwrap(env.objectForKey('PRISM_Y')), 10);
const durMs = Math.max(100, parseInt(ObjC.unwrap(env.objectForKey('PRISM_DUR')), 10) || 800);
const probe = $.CGEventGetLocation($.CGEventCreate(null));
if (probe.x <= 4 && probe.y <= 4) { throw new Error('FAILSAFE_CORNER'); }
const down = $.CGEventCreateMouseEvent(null, $.kCGEventLeftMouseDown, { x: tx, y: ty }, $.kCGMouseButtonLeft);
$.CGEventPost($.kCGHIDEventTap, down);
delay(durMs / 1000.0);
const up = $.CGEventCreateMouseEvent(null, $.kCGEventLeftMouseUp, { x: tx, y: ty }, $.kCGMouseButtonLeft);
$.CGEventPost($.kCGHIDEventTap, up);
"#;
        run_jxa(script, &[("PRISM_X", &xs), ("PRISM_Y", &ys), ("PRISM_DUR", &durs)])
            .map_err(map_failsafe)?;
    }

    #[cfg(target_os = "windows")]
    {
        let ps = r#"
Add-Type @"
using System.Runtime.InteropServices;
public struct PTH { public int X; public int Y; }
public static class WinHold {
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out PTH p);
  [DllImport("user32.dll")] public static extern void mouse_event(uint dwFlags, int dx, int dy, uint dwData, System.UIntPtr dwExtraInfo);
}
"@
$p = New-Object PTH; [void][WinHold]::GetCursorPos([ref]$p)
if ($p.X -le 4 -and $p.Y -le 4) { throw "FAILSAFE_CORNER" }
$dur = [Math]::Max(100, [int]$env:PRISM_DUR)
[WinHold]::mouse_event(0x0002, 0, 0, 0, [System.UIntPtr]::Zero)
Start-Sleep -Milliseconds $dur
[WinHold]::mouse_event(0x0004, 0, 0, 0, [System.UIntPtr]::Zero)
"#;
        run_ps(ps, &[("PRISM_DUR", &durs)]).map_err(map_failsafe)?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = (xs, ys, durs);
        return Err("Удержание мыши поддерживается на macOS и Windows".to_string());
    }

    Ok(json!({ "stdout": format!("Удержание ({x},{y}) {dur}мс"), "stderr": "", "status": 0 }))
}

pub fn cursor_scroll(x: Option<i32>, y: Option<i32>, dy: i32) -> Result<Value, String> {
    if let (Some(px), Some(py)) = (x, y) {
        cursor_move(px, py, false)?;
    } else {
        reset_abort();
    }
    check_abort_only()?;
    let delta = dy.clamp(-30, 30);
    let ds = delta.to_string();

    #[cfg(target_os = "macos")]
    {
        let script = r#"
ObjC.import('CoreGraphics');
const dy = parseInt(ObjC.unwrap($.NSProcessInfo.processInfo.environment.objectForKey('PRISM_DY')), 10);
const ev = $.CGEventCreateScrollWheelEvent(null, $.kCGScrollEventUnitLine, 1, dy);
$.CGEventPost($.kCGHIDEventTap, ev);
"#;
        run_jxa(script, &[("PRISM_DY", &ds)])?;
    }

    #[cfg(target_os = "windows")]
    {
        let ps = r#"
Add-Type @"
using System.Runtime.InteropServices;
public static class WinWheel {
  [DllImport("user32.dll")] public static extern void mouse_event(uint dwFlags, int dx, int dy, int dwData, System.UIntPtr dwExtraInfo);
}
"@
$dy = [int]$env:PRISM_DY * 120
[WinWheel]::mouse_event(0x0800, 0, 0, $dy, [System.UIntPtr]::Zero)
"#;
        run_ps(ps, &[("PRISM_DY", &ds)])?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = ds;
        return Err("Прокрутка поддерживается на macOS и Windows".to_string());
    }

    Ok(json!({ "stdout": format!("Прокрутка выполнена (dy={delta})"), "stderr": "", "status": 0 }))
}

pub fn keyboard_type(text: &str) -> Result<Value, String> {
    reset_abort();
    let dec = validate_type_text(text);
    if !dec.allowed {
        return Err(dec.reason);
    }
    check_abort_only()?;

    #[cfg(target_os = "macos")]
    {
        // Безопасная вставка Unicode (включая кириллицу) через env-переменную с восстановлением буфера обмена.
        let script = r#"
ObjC.import('AppKit');
ObjC.import('CoreGraphics');
ObjC.import('Foundation');
const probe = $.CGEventGetLocation($.CGEventCreate(null));
if (probe.x <= 4 && probe.y <= 4) { throw new Error('FAILSAFE_CORNER'); }
const text = ObjC.unwrap($.NSProcessInfo.processInfo.environment.objectForKey('PRISM_INPUT_TEXT')) || '';
const pb = $.NSPasteboard.generalPasteboard;
const prev = pb.stringForType($.NSPasteboardTypeString);
const prevStr = prev ? ObjC.unwrap(prev) : null;
pb.clearContents;
pb.setStringForType($(text), $.NSPasteboardTypeString);
const src = $.CGEventSourceCreate($.kCGEventSourceStateHIDSystemState);
const down = $.CGEventCreateKeyboardEvent(src, 9, true);
$.CGEventSetFlags(down, $.kCGEventFlagMaskCommand);
const up = $.CGEventCreateKeyboardEvent(src, 9, false);
$.CGEventSetFlags(up, $.kCGEventFlagMaskCommand);
$.CGEventPost($.kCGHIDEventTap, down);
delay(0.025);
$.CGEventPost($.kCGHIDEventTap, up);
delay(0.09);
pb.clearContents;
if (typeof prevStr === 'string') { pb.setStringForType($(prevStr), $.NSPasteboardTypeString); }
"#;
        run_jxa(script, &[("PRISM_INPUT_TEXT", text)]).map_err(map_failsafe)?;
    }

    #[cfg(target_os = "windows")]
    {
        // Полноценная структура INPUT (x64-совместимый union) с KEYEVENTF_UNICODE для ввода кириллицы без буфера.
        let ps = r#"
Add-Type @"
using System;
using System.Runtime.InteropServices;
[StructLayout(LayoutKind.Sequential)] public struct MOUSEINPUT { public int dx; public int dy; public uint mouseData; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
[StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
[StructLayout(LayoutKind.Sequential)] public struct HARDWAREINPUT { public uint uMsg; public ushort wParamL; public ushort wParamH; }
[StructLayout(LayoutKind.Explicit)] public struct INPUTUNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; [FieldOffset(0)] public HARDWAREINPUT hi; }
[StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public INPUTUNION u; }
public static class WinType {
  [DllImport("user32.dll", SetLastError=true)] public static extern uint SendInput(uint nInputs, INPUT[] pInputs, int cbSize);
  public static void SendText(string s) {
    foreach (char ch in s) {
      INPUT[] arr = new INPUT[2];
      arr[0].type = 1; arr[0].u.ki.wScan = ch; arr[0].u.ki.dwFlags = 0x0004;
      arr[1].type = 1; arr[1].u.ki.wScan = ch; arr[1].u.ki.dwFlags = 0x0004 | 0x0002;
      SendInput(2, arr, Marshal.SizeOf(typeof(INPUT)));
    }
  }
}
"@
[WinType]::SendText($env:PRISM_INPUT_TEXT)
"#;
        run_ps(ps, &[("PRISM_INPUT_TEXT", text)]).map_err(map_failsafe)?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        return Err("Ввод с клавиатуры поддерживается на macOS и Windows".to_string());
    }

    Ok(json!({ "stdout": format!("Введено символов: {}", text.chars().count()), "stderr": "", "status": 0 }))
}

#[cfg(target_os = "macos")]
fn mac_keycode(key: &str) -> Option<u16> {
    Some(match key {
        "a" => 0, "s" => 1, "d" => 2, "f" => 3, "h" => 4, "g" => 5, "z" => 6, "x" => 7,
        "c" => 8, "v" => 9, "b" => 11, "q" => 12, "w" => 13, "e" => 14, "r" => 15,
        "y" => 16, "t" => 17, "1" => 18, "2" => 19, "3" => 20, "4" => 21, "6" => 22,
        "5" => 23, "9" => 25, "7" => 26, "8" => 28, "0" => 29, "o" => 31, "u" => 32,
        "i" => 34, "p" => 35, "enter" | "return" => 36, "l" => 37, "j" => 38, "k" => 40,
        "n" => 45, "m" => 46, "tab" => 48, "space" => 49, "backspace" => 51,
        "esc" | "escape" => 53, "home" => 115, "pageup" => 116, "delete" => 117,
        "end" => 119, "pagedown" => 121, "left" => 123, "right" => 124, "down" => 125, "up" => 126,
        "f1" => 122, "f2" => 120, "f3" => 99, "f4" => 118, "f5" => 96, "f6" => 97,
        "f7" => 98, "f8" => 100, "f9" => 101, "f10" => 109, "f11" => 103, "f12" => 111,
        _ => return None,
    })
}

#[cfg(target_os = "windows")]
fn win_vk(key: &str) -> Option<u8> {
    if key.len() == 1 {
        let b = key.as_bytes()[0].to_ascii_uppercase();
        if b.is_ascii_alphanumeric() {
            return Some(b);
        }
    }
    Some(match key {
        "backspace" => 0x08, "tab" => 0x09, "enter" | "return" => 0x0D, "esc" | "escape" => 0x1B,
        "space" => 0x20, "pageup" => 0x21, "pagedown" => 0x22, "end" => 0x23, "home" => 0x24,
        "left" => 0x25, "up" => 0x26, "right" => 0x27, "down" => 0x28, "delete" => 0x2E,
        "f1" => 0x70, "f2" => 0x71, "f3" => 0x72, "f4" => 0x73, "f5" => 0x74, "f6" => 0x75,
        "f7" => 0x76, "f8" => 0x77, "f9" => 0x78, "f10" => 0x79, "f11" => 0x7A, "f12" => 0x7B,
        _ => return None,
    })
}

pub fn keyboard_hotkey(combo: &str) -> Result<Value, String> {
    reset_abort();
    let dec = validate_hotkey(combo);
    if !dec.allowed {
        return Err(dec.reason);
    }
    check_abort_only()?;
    let parts: Vec<String> = combo
        .split('+')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let main_key = parts.last().ok_or_else(|| "Пустое сочетание клавиш".to_string())?;
    let mods = &parts[..parts.len().saturating_sub(1)];

    #[cfg(target_os = "macos")]
    {
        let kc = mac_keycode(main_key)
            .ok_or_else(|| format!("Клавиша '{main_key}' не поддерживается на macOS"))?;
        let mod_csv = mods.join(",");
        let kc_s = kc.to_string();
        let script = r#"
ObjC.import('CoreGraphics');
const env = $.NSProcessInfo.processInfo.environment;
const kc = parseInt(ObjC.unwrap(env.objectForKey('PRISM_KC')), 10);
const mods = (ObjC.unwrap(env.objectForKey('PRISM_MODS')) || '').split(',').filter(Boolean);
let flags = 0;
for (const m of mods) {
  if (m === 'cmd' || m === 'meta' || m === 'super') flags |= $.kCGEventFlagMaskCommand;
  if (m === 'ctrl' || m === 'control') flags |= $.kCGEventFlagMaskControl;
  if (m === 'alt' || m === 'option') flags |= $.kCGEventFlagMaskAlternate;
  if (m === 'shift') flags |= $.kCGEventFlagMaskShift;
}
const src = $.CGEventSourceCreate($.kCGEventSourceStateHIDSystemState);
const down = $.CGEventCreateKeyboardEvent(src, kc, true);
const up = $.CGEventCreateKeyboardEvent(src, kc, false);
if (flags) { $.CGEventSetFlags(down, flags); $.CGEventSetFlags(up, flags); }
$.CGEventPost($.kCGHIDEventTap, down);
delay(0.025);
$.CGEventPost($.kCGHIDEventTap, up);
"#;
        run_jxa(script, &[("PRISM_KC", &kc_s), ("PRISM_MODS", &mod_csv)])?;
    }

    #[cfg(target_os = "windows")]
    {
        let vk = win_vk(main_key)
            .ok_or_else(|| format!("Клавиша '{main_key}' не поддерживается на Windows"))?;
        let mod_csv = mods.join(",");
        let vk_s = vk.to_string();
        let ps = r#"
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class WinKey {
  [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
}
"@
$vk = [byte]$env:PRISM_VK
$mods = @($env:PRISM_MODS -split ',' | Where-Object { $_ -ne '' })
$mvks = New-Object System.Collections.Generic.List[byte]
foreach ($m in $mods) {
  if ($m -eq 'ctrl' -or $m -eq 'control' -or $m -eq 'cmd') { $mvks.Add(0x11) }
  elseif ($m -eq 'alt' -or $m -eq 'option') { $mvks.Add(0x12) }
  elseif ($m -eq 'shift') { $mvks.Add(0x10) }
  elseif ($m -eq 'meta' -or $m -eq 'super' -or $m -eq 'win') { $mvks.Add(0x5B) }
}
foreach ($b in $mvks) { [WinKey]::keybd_event($b, 0, 0, [UIntPtr]::Zero) }
[WinKey]::keybd_event($vk, 0, 0, [UIntPtr]::Zero)
Start-Sleep -Milliseconds 25
[WinKey]::keybd_event($vk, 0, 2, [UIntPtr]::Zero)
for ($i = $mvks.Count - 1; $i -ge 0; $i--) { [WinKey]::keybd_event($mvks[$i], 0, 2, [UIntPtr]::Zero) }
"#;
        run_ps(ps, &[("PRISM_VK", &vk_s), ("PRISM_MODS", &mod_csv)])?;
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = (main_key, mods);
        return Err("Горячие клавиши поддерживаются на macOS и Windows".to_string());
    }

    Ok(json!({ "stdout": format!("Нажато сочетание: {combo}"), "stderr": "", "status": 0 }))
}

#[allow(dead_code)]
fn map_failsafe(err: String) -> String {
    if err.contains("FAILSAFE_CORNER") {
        ABORT_REQUESTED.store(true, Ordering::SeqCst);
        "Аварийная остановка: курсор уведён в верхний левый угол (0, 0)".to_string()
    } else {
        err
    }
}

pub fn parse_xy(target: &str) -> Result<(i32, i32), String> {
    let cleaned = target.trim().trim_matches(|c| matches!(c, '(' | ')' | '[' | ']'));
    let (xs, ys) = cleaned
        .split_once(',')
        .or_else(|| cleaned.split_once('x'))
        .or_else(|| cleaned.split_once(' '))
        .ok_or_else(|| "Укажи координаты в формате x,y (например 640,420)".to_string())?;
    let x = xs.trim().parse::<i32>().map_err(|_| "Некорректная координата X".to_string())?;
    let y = ys.trim().parse::<i32>().map_err(|_| "Некорректная координата Y".to_string())?;
    Ok((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xy_formats() {
        assert_eq!(parse_xy("640, 420").unwrap(), (640, 420));
        assert_eq!(parse_xy("(120,340)").unwrap(), (120, 340));
        assert_eq!(parse_xy("800x600").unwrap(), (800, 600));
        assert!(parse_xy("invalid").is_err());
    }
}

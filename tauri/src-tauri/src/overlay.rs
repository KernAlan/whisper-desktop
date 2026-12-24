//! The status window, drawn by hand: a web view cost about 400 MB while recording.
//! It never takes focus. It exists only while there is something to show.

use crate::audio::BARS;
use crate::log::log;
use fontdue::{Font, FontSettings};
use std::cell::RefCell;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager, PhysicalPosition, Window};

const LABEL: &str = "overlay";
const W: f32 = 380.0;
const H: f32 = 200.0;
/// x, y, width, height, in logical pixels.
const CLOSE: [f32; 4] = [W - 34.0, 4.0, 28.0, 24.0];
const RETRY: [f32; 4] = [28.0, 162.0, 130.0, 24.0];

const BG: u32 = 0x171310;
const RAISED: u32 = 0x1d1813;
const EDGE: u32 = 0x362c17;
const INK: u32 = 0xece4d3;
const MUTED: u32 = 0x948a7c;
const FAINT: u32 = 0x6d6355;
const ACCENT: u32 = 0xd4a437;
const BRIGHT: u32 = 0xecc45f;
const RECORDING: u32 = 0xe0655a;
const WORKING: u32 = 0xd9b04a;
const DONE: u32 = 0x93bf7f;

#[derive(Clone)]
struct View {
    status: String,
    text: String,
    levels: [f32; BARS],
}

static VIEW: Mutex<View> = Mutex::new(View { status: String::new(), text: String::new(), levels: [0.0; BARS] });
/// Held while the window is created or removed, so the two never overlap.
static TURN: Mutex<()> = Mutex::new(());

struct Screen {
    surface: softbuffer::Surface<Window, Window>,
    regular: Font,
    bold: Font,
}

thread_local! {
    // Drawing surfaces belong to the main thread.
    static SCREEN: RefCell<Option<Screen>> = const { RefCell::new(None) };
}

pub fn is_open(app: &AppHandle) -> bool {
    app.get_window(LABEL).is_some()
}

pub fn levels(levels: [f32; BARS]) {
    VIEW.lock().unwrap().levels = levels;
}

/// "Ready" closes the window; anything else opens it and shows that status.
pub fn set(app: &AppHandle, status: &str, text: &str) {
    {
        let mut view = VIEW.lock().unwrap();
        view.status = status.into();
        view.text = text.into();
        if status != "Listening" {
            view.levels = [0.0; BARS];
        }
    }
    let app = app.clone();
    // Off the event thread: creating a window from a handler deadlocks on Windows.
    std::thread::spawn(move || {
        let _turn = TURN.lock().unwrap();
        let ready = VIEW.lock().unwrap().status == "Ready";
        match (ready, app.get_window(LABEL)) {
            (true, Some(window)) => close(&app, window),
            (false, None) => {
                if let Err(error) = open(&app) {
                    log!("status window: {error}");
                }
            }
            _ => {}
        }
    });
}

fn open(app: &AppHandle) -> Result<(), String> {
    let window = tauri::window::WindowBuilder::new(app, LABEL)
        .title("Whisper Desktop")
        .inner_size(W as f64, H as f64)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .focused(false)
        .focusable(false)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;
    place(app, &window).map_err(|e| e.to_string())?;
    let for_screen = window.clone();
    app.run_on_main_thread(move || match screen(for_screen) {
        Ok(screen) => SCREEN.with(|slot| *slot.borrow_mut() = Some(screen)),
        Err(error) => log!("status window: {error}"),
    })
    .map_err(|e| e.to_string())?;
    window.show().map_err(|e| e.to_string())?;
    animate(app.clone(), window);
    Ok(())
}

fn close(app: &AppHandle, window: Window) {
    remember(app, &window);
    let _ = app.run_on_main_thread(move || {
        SCREEN.with(|slot| slot.borrow_mut().take());
        let _ = window.destroy();
    });
    // Wait until it is gone, so the next status does not find a dying window.
    for _ in 0..100 {
        if app.get_window(LABEL).is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn screen(window: Window) -> Result<Screen, String> {
    let context = softbuffer::Context::new(window.clone()).map_err(|e| e.to_string())?;
    Ok(Screen {
        surface: softbuffer::Surface::new(&context, window).map_err(|e| e.to_string())?,
        regular: font(&["C:/Windows/Fonts/segoeui.ttf", "/System/Library/Fonts/Supplemental/Arial.ttf"])?,
        bold: font(&["C:/Windows/Fonts/segoeuib.ttf", "/System/Library/Fonts/Supplemental/Arial Bold.ttf"])?,
    })
}

fn font(paths: &[&str]) -> Result<Font, String> {
    let bytes = paths
        .iter()
        .find_map(|path| std::fs::read(path).ok())
        .ok_or("no system font")?;
    Font::from_bytes(bytes, FontSettings::default()).map_err(str::to_string)
}

/// Redraws, and handles dragging and the two buttons, while the window exists.
fn animate(app: AppHandle, window: Window) {
    std::thread::spawn(move || {
        let mut was_down = mouse_down();
        let mut grip: Option<(f64, f64)> = None;
        while app.get_window(LABEL).is_some() {
            let down = mouse_down();
            if let (Ok(mouse), Ok(at), Ok(inside_at), Ok(scale)) =
                (app.cursor_position(), window.outer_position(), window.inner_position(), window.scale_factor())
            {
                let x = (mouse.x - inside_at.x as f64) / scale;
                let y = (mouse.y - inside_at.y as f64) / scale;
                let inside = |r: [f32; 4]| {
                    (x as f32) >= r[0] && (x as f32) < r[0] + r[2] && (y as f32) >= r[1] && (y as f32) < r[1] + r[3]
                };
                if down && !was_down && inside([0.0, 0.0, W, H]) {
                    if inside(CLOSE) {
                        crate::cancel(&app);
                    } else if inside(RETRY) && is_error(&VIEW.lock().unwrap().status) {
                        crate::retry(&app);
                    } else {
                        grip = Some((mouse.x - at.x as f64, mouse.y - at.y as f64));
                    }
                }
                if !down {
                    grip = None;
                }
                if let Some((dx, dy)) = grip {
                    let _ = window.set_position(PhysicalPosition::new((mouse.x - dx) as i32, (mouse.y - dy) as i32));
                }
            }
            was_down = down;
            let view = VIEW.lock().unwrap().clone();
            let size = window.inner_size().ok();
            let scale = window.scale_factor().unwrap_or(1.0) as f32;
            let _ = app.run_on_main_thread(move || {
                SCREEN.with(|slot| {
                    if let (Some(screen), Some(size)) = (slot.borrow_mut().as_mut(), size) {
                        draw(screen, &view, size.width, size.height, scale);
                    }
                });
            });
            std::thread::sleep(Duration::from_millis(33));
        }
    });
}

#[cfg(windows)]
fn mouse_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    let primary = unsafe { if GetSystemMetrics(SM_SWAPBUTTON) != 0 { 2 } else { 1 } };
    unsafe { GetAsyncKeyState(primary) < 0 }
}

#[cfg(target_os = "macos")]
fn mouse_down() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    }
    unsafe { CGEventSourceButtonState(0, 0) }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn mouse_down() -> bool {
    false
}

fn remember(app: &AppHandle, window: &Window) {
    let Ok(at) = window.outer_position() else {
        return;
    };
    let state = app.state::<crate::State>();
    let mut options = state.options.lock().unwrap();
    if options.window != Some((at.x, at.y)) {
        options.window = Some((at.x, at.y));
        crate::store::save(app, &options);
    }
}

/// Where it was last left, if that is still on a screen; else the bottom right.
fn place(app: &AppHandle, window: &Window) -> tauri::Result<()> {
    let saved = app.state::<crate::State>().options.lock().unwrap().window;
    let on_screen = |&(x, y): &(i32, i32)| {
        app.available_monitors().unwrap_or_default().iter().any(|monitor| {
            let area = monitor.work_area();
            let right = area.position.x + area.size.width as i32;
            let bottom = area.position.y + area.size.height as i32;
            x >= area.position.x && y >= area.position.y && x < right - 50 && y < bottom - 50
        })
    };
    if let Some((x, y)) = saved.filter(on_screen) {
        return window.set_position(PhysicalPosition::new(x, y));
    }
    if let Some(monitor) = app.primary_monitor()? {
        let area = monitor.work_area(); // excludes the taskbar and Dock
        let size = window.outer_size()?;
        let margin = (16.0 * monitor.scale_factor()) as i32;
        window.set_position(PhysicalPosition::new(
            area.position.x + area.size.width as i32 - size.width as i32 - margin,
            area.position.y + area.size.height as i32 - size.height as i32 - margin,
        ))?;
    }
    Ok(())
}

fn is_error(status: &str) -> bool {
    !["Ready", "Listening", "Transcribing", "Cleaning up", "Inserted"].contains(&status)
}

struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: usize,
    height: usize,
    scale: f32,
}

fn mix(under: u32, over: u32, alpha: f32) -> u32 {
    let channel = |shift: u32| {
        let (a, b) = (((under >> shift) & 255) as f32, ((over >> shift) & 255) as f32);
        ((a + (b - a) * alpha) as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

impl Canvas<'_> {
    fn dot(&mut self, x: i32, y: i32, color: u32, alpha: f32) {
        if x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height {
            let pixel = &mut self.pixels[y as usize * self.width + x as usize];
            *pixel = mix(*pixel, color, alpha);
        }
    }

    /// A rounded rectangle, smoothed at the corners.
    fn rect(&mut self, [x, y, w, h]: [f32; 4], radius: f32, color: u32) {
        let s = self.scale;
        let (x, y, w, h, r) = (x * s, y * s, w * s, h * s, (radius * s).min(w * s / 2.0).min(h * s / 2.0));
        for py in y.floor() as i32..(y + h).ceil() as i32 {
            for px in x.floor() as i32..(x + w).ceil() as i32 {
                let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                let dx = (x + r - cx).max(cx - (x + w - r)).max(0.0);
                let dy = (y + r - cy).max(cy - (y + h - r)).max(0.0);
                let alpha = (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
                self.dot(px, py, color, alpha);
            }
        }
    }

    fn width_of(&self, font: &Font, text: &str, size: f32, spacing: f32) -> f32 {
        text.chars().map(|c| font.metrics(c, size).advance_width + spacing).sum()
    }

    /// `y` is the baseline.
    fn text(&mut self, font: &Font, text: &str, x: f32, y: f32, size: f32, color: u32, spacing: f32) {
        let s = self.scale;
        let mut pen = x * s;
        for c in text.chars() {
            let (m, coverage) = font.rasterize(c, size * s);
            let left = pen.round() as i32 + m.xmin;
            let top = (y * s).round() as i32 - m.ymin - m.height as i32;
            for (i, &value) in coverage.iter().enumerate() {
                let (col, row) = ((i % m.width) as i32, (i / m.width) as i32);
                self.dot(left + col, top + row, color, value as f32 / 255.0);
            }
            pen += m.advance_width + spacing * s;
        }
    }

    /// Splits into lines that fit, keeping at most `lines`.
    fn wrap(&self, font: &Font, text: &str, size: f32, width: f32, lines: usize) -> Vec<String> {
        let mut out = vec![String::new()];
        for word in text.split_whitespace() {
            let count = out.len();
            let line = out.last_mut().unwrap();
            let longer = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if line.is_empty() || self.width_of(font, &longer, size, 0.0) <= width {
                *line = longer;
            } else if count < lines {
                out.push(word.to_string());
            } else {
                line.push('…');
                break;
            }
        }
        out
    }
}

fn draw(screen: &mut Screen, view: &View, width: u32, height: u32, scale: f32) {
    let (Some(w), Some(h)) = (width.try_into().ok(), height.try_into().ok()) else {
        return;
    };
    if screen.surface.resize(w, h).is_err() {
        return;
    }
    let Ok(mut buffer) = screen.surface.buffer_mut() else {
        return;
    };
    let mut c = Canvas { pixels: &mut buffer, width: width as usize, height: height as usize, scale };
    paint(&mut c, &screen.regular, &screen.bold, view);
    let _ = buffer.present();
}

fn paint(c: &mut Canvas, regular: &Font, bold: &Font, view: &View) {
    c.pixels.fill(BG);
    let title = "WHISPER DESKTOP";
    let span = c.width_of(bold, title, 10.0, 2.8);
    c.text(bold, title, (W - span) / 2.0, 20.0, 10.0, MUTED, 2.8);
    c.text(regular, "×", CLOSE[0] + 9.0, 22.0, 18.0, MUTED, 0.0);
    c.rect([0.0, 30.0, W, 1.0], 0.0, 0x4a241f);

    let error = is_error(&view.status);
    let (color, label) = match view.status.as_str() {
        "Listening" => (RECORDING, "Recording"),
        "Transcribing" | "Cleaning up" => (WORKING, "Working"),
        "Inserted" => (DONE, "Inserted at your cursor"),
        _ => (RECORDING, "Your audio is kept"),
    };
    let status = if error { "Problem".to_string() } else { view.status.to_uppercase() };
    c.text(bold, &status, 16.0, 52.0, 12.0, color, 2.0);
    if view.status == "Listening" {
        let key = if cfg!(target_os = "macos") { "Cmd+Shift+Space" } else { "Ctrl+Shift+Space" };
        let hint = format!("{key} to finish · Esc cancels");
        let span = c.width_of(regular, &hint, 11.0, 0.0);
        c.text(regular, &hint, W - 16.0 - span, 52.0, 11.0, MUTED, 0.0);
    }

    let panel = |c: &mut Canvas, r: [f32; 4]| {
        c.rect(r, 10.0, EDGE);
        c.rect([r[0] + 1.0, r[1] + 1.0, r[2] - 2.0, r[3] - 2.0], 9.0, RAISED);
    };
    panel(c, [16.0, 62.0, W - 32.0, 58.0]);
    let start = (W - (BARS as f32 * 7.0 - 3.0)) / 2.0;
    for (i, peak) in view.levels.iter().enumerate() {
        // Raw microphone levels are small; a square root lifts quiet speech into view.
        let level = if *peak < 0.008 { 0.0 } else { peak.sqrt() * 2.3 };
        let tall = 42.0 * level.clamp(0.06, 1.0);
        let color = if view.status == "Listening" { BRIGHT } else { mix(RAISED, ACCENT, 0.45) };
        c.rect([start + i as f32 * 7.0, 91.0 - tall / 2.0, 4.0, tall], 2.0, color);
    }

    panel(c, [16.0, 128.0, W - 32.0, 62.0]);
    c.text(bold, &label.to_uppercase(), 28.0, 144.0, 10.0, FAINT, 2.0);
    let body = match view.status.as_str() {
        "Listening" => "Listening…",
        _ if error => &view.status,
        _ => &view.text,
    };
    let lines = c.wrap(regular, body, 13.0, W - 56.0, if error { 1 } else { 2 });
    for (i, line) in lines.iter().enumerate() {
        c.text(regular, line, 28.0, 161.0 + i as f32 * 18.0, 13.0, INK, 0.0);
    }
    if error {
        c.rect(RETRY, 6.0, ACCENT);
        c.text(bold, "Retry saved audio", RETRY[0] + 12.0, RETRY[1] + 16.0, 11.0, 0x1d1509, 0.0);
    }
    c.rect([0.0, 0.0, W, 1.0], 0.0, 0x3d3218);
    c.rect([0.0, H - 1.0, W, 1.0], 0.0, 0x3d3218);
    c.rect([0.0, 0.0, 1.0, H], 0.0, 0x3d3218);
    c.rect([W - 1.0, 0.0, 1.0, H], 0.0, 0x3d3218);
}

// The screen picker (docs/native-ui.md): a layer over every monitor that takes the mouse while a step waits on
// it, in one of two modes. Region: drag a rectangle, its size under it. Point: a loupe of magnified pixels follows the
// pointer with the color's hex under it; a click picks. It shows a frame of the screens copied before it opened
// (core::screen::grab_screens, on the step's worker; stage), so it never reads its own pixels and what is picked is what
// was there. Esc or a right click cancels. A plain popup window painted with GDI in screen px: the process is per-monitor
// DPI aware, so the frame is drawn 1:1 on every monitor, and the loupe and labels scale with the monitor under them
// (pure::loupe_place, region_label). UI thread only (N14); it takes no lock the hook thread holds (N18).
use std::{cell::RefCell, sync::Mutex, time::Duration};

use slint::{Timer, TimerMode};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM},
        Graphics::Gdi::{
            AlphaBlend, BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject,
            DrawTextW, EndPaint, FillRect, FrameRect, GetTextExtentPoint32W, InvalidateRect, RoundRect, SelectObject, SetBkMode, SetStretchBltMode,
            SetTextColor, SetViewportOrgEx, StretchBlt, AC_SRC_OVER, BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLORONCOLOR, DEFAULT_CHARSET,
            DT_CENTER, DT_SINGLELINE, DT_VCENTER, FW_SEMIBOLD, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, SetCapture, VK_ESCAPE},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, LoadCursorW, RegisterClassW, SetCursor, SetForegroundWindow, ShowWindow,
                IDC_CROSS, SW_SHOW, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP,
                WM_SETCURSOR, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
};

use crate::{brand, core, pure, win};

const POLL: Duration = Duration::from_millis(40); // Esc, polled too: Windows may refuse the window the focus
const DIM: u8 = 135; // black over the frame outside a region, out of 255 (it shows at 47 %)
                     // Labels: a dark pill (the popups' --pop-glass, its --line edge) with --t1 text, 12 / 600, 24 px high, radius 8
const LABEL_BG: COLORREF = COLORREF(0x0025_282a);
const LABEL_EDGE: COLORREF = COLORREF(0x0045_4a4c);
const LABEL_TEXT: COLORREF = COLORREF(0x00f5_f9fa);
const LABEL_H: f32 = 24.0;
// The region's and the loupe's edge: light inside, dark outside, so it shows on any screen
const EDGE_LIGHT: COLORREF = COLORREF(0x00f5_f9fa);
const EDGE_DARK: COLORREF = COLORREF(0x0000_0000);

// The screens as they were: `rect` in screen px (the virtual screen), a top-down 32-bit DIB copied on the step's worker
// (screen::grab_screens). The one copy: the picker paints from it and picks from its bits.
pub struct Frame {
    pub rect: [i32; 4],
    bitmap: HBITMAP,
    bits: *const u8,
}

// A GDI bitmap is the process's; one thread uses it at a time (the worker makes it, the UI thread shows it)
unsafe impl Send for Frame {}

impl Frame {
    // `bitmap`: a top-down 32-bit DIB the size of `rect`, `bits` its pixels; the frame deletes it
    pub unsafe fn new(rect: [i32; 4], bitmap: HBITMAP, bits: *const u8) -> Frame {
        Frame { rect, bitmap, bits }
    }

    // Its pixels, top-down 4-byte BGR
    fn bgra(&self) -> &[u8] {
        let [l, t, r, b] = self.rect;
        unsafe { std::slice::from_raw_parts(self.bits, ((r - l) * (b - t) * 4) as usize) }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Region,
    Point,
}

// What was picked: a region (screen px) and its pixels from the frame, or a pixel's color
pub enum Picked {
    Region { area: [i32; 4], bgra: Vec<u8> },
    Point { rgb: (u8, u8, u8) },
}

// The frame the pick `id` shows: copied on the step's worker before it asks for the picker (one at a time: a newer
// pick's replaces it, and that older pick then opens on nothing and ends)
static STAGED: Mutex<Option<(u64, Frame)>> = Mutex::new(None);

pub fn stage(id: u64, frame: Frame) {
    *STAGED.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, frame));
}

fn staged(id: u64) -> Option<Frame> {
    STAGED.lock().unwrap_or_else(|e| e.into_inner()).take_if(|(i, _)| *i == id).map(|(_, f)| f)
}

// A GDI memory DC with a frame's bitmap selected (it must go before the frame: a selected bitmap can't be deleted)
struct Canvas {
    dc: HDC,
    old: HGDIOBJ,
}

impl Canvas {
    unsafe fn on(frame: &Frame) -> Option<Canvas> {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let old = SelectObject(dc, frame.bitmap.into());
        Some(Canvas { dc, old })
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteDC(self.dc);
        }
    }
}

// (fields drop in this order: the canvases before their frames)
struct Picker {
    id: u64,
    hwnd: HWND,
    back: HWND, // the window in front before it: it gets the keyboard back (finish)
    mode: Mode,
    bright: Canvas,
    dim: Option<Canvas>, // Region: a black pixel, blended over the frame outside the region
    frame: Frame,
    _black: Option<Frame>, // the dim's pixel, kept while it is selected
    font: HFONT,
    at: (i32, i32),           // the pointer, screen px
    drag: Option<(i32, i32)>, // where the drag started
    shown: Option<[i32; 4]>,  // what the overlay covers now (screen px): repainted when it moves
    done: Option<Box<dyn FnOnce(Option<Picked>)>>,
    font_scale: f32,
}

thread_local! {
    static PICKER: RefCell<Option<Picker>> = const { RefCell::new(None) };
    static ESC: Timer = Timer::default(); // kept: it is stopped from its own callback
}

// Opens the picker on the staged frame for the pick `id`; `done` gets what was picked (None: cancelled, or no frame)
pub fn open(id: u64, mode: Mode, done: impl FnOnce(Option<Picked>) + 'static) {
    finish(None);
    let Some(frame) = staged(id) else {
        done(None);
        return;
    };
    match unsafe { make(id, mode, frame, Box::new(done)) } {
        Ok(p) => {
            let hwnd = p.hwnd;
            PICKER.with(|s| *s.borrow_mut() = Some(p));
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
            core::emit(core::UiEvent::Focus(hwnd.0 as isize));
            ESC.with(|t| {
                t.start(TimerMode::Repeated, POLL, || {
                    if unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } < 0 {
                        finish(None);
                    }
                })
            });
        }
        Err(done) => done(None),
    }
}

// The step stopped waiting (its run stopped, its wait was up): the picker goes, if it's still this pick's, and so does
// its frame if it never opened
pub fn close(id: u64) {
    drop(staged(id));
    if PICKER.with(|s| s.borrow().as_ref().is_some_and(|p| p.id == id)) {
        finish(None);
    }
}

unsafe fn make(id: u64, mode: Mode, frame: Frame, done: Box<dyn FnOnce(Option<Picked>)>) -> Result<Picker, Box<dyn FnOnce(Option<Picked>)>> {
    let [left, top, right, bottom] = frame.rect;
    let (w, h) = (right - left, bottom - top);
    let Some(bright) = Canvas::on(&frame) else { return Err(done) };
    let black = match mode {
        Mode::Region => match core::screen::dib(1, 1) {
            Some((b, bits)) => Some(Frame::new([0, 0, 1, 1], b, bits)),
            None => return Err(done),
        },
        Mode::Point => None,
    };
    let dim = match &black {
        Some(f) => match Canvas::on(f) {
            Some(c) => Some(c),
            None => return Err(done),
        },
        None => None,
    };
    let Ok(module) = GetModuleHandleW(None) else { return Err(done) };
    let instance = HINSTANCE(module.0);
    let name = HSTRING::from(brand::PICKER_CLASS);
    let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: PCWSTR(name.as_ptr()), ..Default::default() };
    RegisterClassW(&class); // fails harmlessly once it's registered
    let Ok(hwnd) =
        CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, &name, &HSTRING::from(brand::NAME), WS_POPUP, left, top, w, h, None, None, Some(instance), None)
    else {
        return Err(done);
    };
    let at = win::cursor();
    Ok(Picker {
        id,
        hwnd,
        back: GetForegroundWindow(),
        mode,
        bright,
        dim,
        frame,
        _black: black,
        font: HFONT::default(),
        at,
        drag: None,
        shown: None,
        done: Some(done),
        font_scale: 0.0,
    })
}

// Ends the picker (if one is open) with this result
fn finish(result: Option<Picked>) {
    let Some(p) = PICKER.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.take())) else { return };
    ESC.with(|t| t.stop());
    unsafe {
        let _ = ReleaseCapture();
        // Before its window goes: after that, which window gets the keyboard is Windows' choice
        crate::app::let_go_foreground(p.hwnd, p.back);
        let _ = DestroyWindow(p.hwnd);
        if !p.font.is_invalid() {
            let _ = DeleteObject(p.font.into());
        }
    }
    let Picker { mut done, .. } = p;
    if let Some(done) = done.take() {
        done(result);
    }
}

// What a message asks of the picker once its state is let go (finish needs it)
enum Then {
    Nothing,
    Finish(Option<Picked>),
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            if let Ok(c) = LoadCursorW(None, IDC_CROSS) {
                SetCursor(Some(c));
            }
            return LRESULT(1);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            PICKER.with(|s| match s.try_borrow_mut() {
                Ok(mut s) if s.as_ref().is_some_and(|p| p.hwnd == hwnd) => paint(s.as_mut().unwrap()),
                _ => {
                    let mut ps = PAINTSTRUCT::default();
                    BeginPaint(hwnd, &mut ps);
                    let _ = EndPaint(hwnd, &ps);
                }
            });
            return LRESULT(0);
        }
        // a click ends the picker on its button's release, so the release doesn't reach the window under it
        WM_RBUTTONDOWN => return LRESULT(0),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_KEYDOWN => {}
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    let then = PICKER.with(|s| {
        let Ok(mut s) = s.try_borrow_mut() else { return Then::Nothing };
        let Some(p) = s.as_mut().filter(|p| p.hwnd == hwnd) else { return Then::Nothing };
        // the pointer in screen px: client px from the window's corner, which is the frame's
        let at = ((lp.0 & 0xffff) as i16 as i32 + p.frame.rect[0], ((lp.0 >> 16) & 0xffff) as i16 as i32 + p.frame.rect[1]);
        match msg {
            WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => Then::Finish(None),
            WM_RBUTTONUP => Then::Finish(None),
            WM_MOUSEMOVE => {
                p.at = at;
                refresh(p);
                Then::Nothing
            }
            WM_LBUTTONDOWN => {
                p.at = at;
                p.drag = Some(at);
                SetCapture(hwnd);
                refresh(p);
                Then::Nothing
            }
            WM_LBUTTONUP if p.mode == Mode::Point => {
                let _ = ReleaseCapture();
                match p.drag.take().and(pure::frame_pixel(p.frame.rect, at.0, at.1)) {
                    Some(i) => Then::Finish(Some(Picked::Point { rgb: (p.frame.bgra()[i + 2], p.frame.bgra()[i + 1], p.frame.bgra()[i]) })),
                    None => Then::Nothing,
                }
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                let Some(start) = p.drag.take() else { return Then::Nothing };
                match pure::drag_rect(start, at, p.frame.rect).filter(|r| pure::is_region(*r)) {
                    Some(area) => Then::Finish(Some(Picked::Region { area, bgra: crop(&p.frame, area) })),
                    // a click: start again
                    None => {
                        refresh(p);
                        Then::Nothing
                    }
                }
            }
            _ => Then::Nothing,
        }
    });
    if let Then::Finish(r) = then {
        finish(r);
    }
    LRESULT(0)
}

// A region's pixels out of the frame, top-down 4-byte BGR
fn crop(frame: &Frame, area: [i32; 4]) -> Vec<u8> {
    let w = (area[2] - area[0]) as usize * 4;
    let mut out = Vec::with_capacity(w * (area[3] - area[1]) as usize);
    for y in area[1]..area[3] {
        if let Some(i) = pure::frame_pixel(frame.rect, area[0], y) {
            out.extend_from_slice(&frame.bgra()[i..i + w]);
        }
    }
    out
}

// The overlay where it is now (screen px), and how big its labels' text is: the region with its edge and label, or the
// loupe and its label
fn overlay(p: &mut Picker) -> Option<([i32; 4], [i32; 4], [i32; 4])> {
    let (mon, scale) = win::monitor_full_at(p.at.0, p.at.1);
    let mon = [mon.left, mon.top, mon.right, mon.bottom];
    let label_h = (LABEL_H * scale).round() as i32;
    unsafe { font_for(p, scale) };
    match p.mode {
        Mode::Point => {
            let (loupe, label) = pure::loupe_place(p.at, mon, scale, label_h);
            // (edge draws 2 px outside it)
            let all = [loupe[0].min(label[0]) - 2, loupe[1].min(label[1]) - 2, loupe[2].max(label[2]) + 2, loupe[3].max(label[3]) + 2];
            Some((loupe, label, all))
        }
        Mode::Region => {
            let r = pure::drag_rect(p.drag?, p.at, p.frame.rect)?;
            let text = size_text(r);
            let tw = unsafe { text_width(p, &text) } + (24.0 * scale) as i32;
            let label = pure::region_label(r, mon, scale, tw, label_h);
            let all = [r[0].min(label[0]) - 2, r[1].min(label[1]) - 2, r[2].max(label[2]) + 2, r[3].max(label[3]) + 2];
            Some((r, label, all))
        }
    }
}

fn size_text(r: [i32; 4]) -> String {
    format!("{} × {}", r[2] - r[0], r[3] - r[1])
}

// The pointer moved or a drag began or ended: what the overlay covered and what it covers now are painted again
fn refresh(p: &mut Picker) {
    let now = overlay(p).map(|o| o.2);
    for r in [p.shown, now].into_iter().flatten() {
        let rc = RECT { left: r[0] - p.frame.rect[0], top: r[1] - p.frame.rect[1], right: r[2] - p.frame.rect[0], bottom: r[3] - p.frame.rect[1] };
        unsafe {
            let _ = InvalidateRect(Some(p.hwnd), Some(&rc), false);
        }
    }
    p.shown = now;
}

unsafe fn font_for(p: &mut Picker, scale: f32) {
    if p.font_scale == scale && !p.font.is_invalid() {
        return;
    }
    if !p.font.is_invalid() {
        let _ = DeleteObject(p.font.into());
    }
    p.font = CreateFontW(
        -((12.0 * scale).round() as i32),
        0,
        0,
        0,
        FW_SEMIBOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        0,
        w!("Segoe UI Variable Text"),
    );
    p.font_scale = scale;
}

unsafe fn text_width(p: &Picker, text: &str) -> i32 {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let old = SelectObject(p.bright.dc, p.font.into());
    let mut size = SIZE::default();
    let _ = GetTextExtentPoint32W(p.bright.dc, &wide, &mut size);
    SelectObject(p.bright.dc, old);
    size.cx
}

// Paints what WM_PAINT asks for: the frame (dimmed outside a region), then the overlay, into a buffer the size of the
// part asked for, then onto the window in one go
unsafe fn paint(p: &mut Picker) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(p.hwnd, &mut ps);
    let c = ps.rcPaint;
    let (cw, ch) = (c.right - c.left, c.bottom - c.top);
    if cw > 0 && ch > 0 {
        let buf = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, cw, ch);
        let old = SelectObject(buf, bmp.into());
        // the buffer in screen px: window px less the frame's corner
        let (ox, oy) = (p.frame.rect[0], p.frame.rect[1]);
        let _ = SetViewportOrgEx(buf, -(c.left + ox), -(c.top + oy), None);
        let _ = BitBlt(buf, c.left + ox, c.top + oy, cw, ch, Some(p.bright.dc), c.left, c.top, SRCCOPY);
        if let Some(dim) = &p.dim {
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: DIM, AlphaFormat: 0 };
            let _ = AlphaBlend(buf, c.left + ox, c.top + oy, cw, ch, dim.dc, 0, 0, 1, 1, blend);
        }
        if let Some((a, label, _)) = overlay(p) {
            match p.mode {
                Mode::Region => {
                    let _ = BitBlt(buf, a[0], a[1], a[2] - a[0], a[3] - a[1], Some(p.bright.dc), a[0] - ox, a[1] - oy, SRCCOPY);
                    edge(buf, a);
                    pill(buf, p, label, &size_text(a), None);
                }
                Mode::Point => {
                    let n = pure::LOUPE_CELLS;
                    let (sx, sy) = (p.at.0 - n / 2 - ox, p.at.1 - n / 2 - oy);
                    SetStretchBltMode(buf, COLORONCOLOR);
                    let _ = StretchBlt(buf, a[0], a[1], a[2] - a[0], a[3] - a[1], Some(p.bright.dc), sx, sy, n, n, SRCCOPY);
                    edge(buf, a);
                    // the picked pixel's cell
                    let cell = (a[2] - a[0]) / n;
                    let (cx, cy) = (a[0] + cell * (n / 2), a[1] + cell * (n / 2));
                    edge(buf, [cx, cy, cx + cell, cy + cell]);
                    let rgb = pure::frame_pixel(p.frame.rect, p.at.0, p.at.1).map(|i| (p.frame.bgra()[i + 2], p.frame.bgra()[i + 1], p.frame.bgra()[i]));
                    if let Some(rgb) = rgb {
                        pill(buf, p, label, &pure::color_texts(rgb).0, Some(rgb));
                    }
                }
            }
        }
        let _ = SetViewportOrgEx(buf, 0, 0, None);
        let _ = BitBlt(hdc, c.left, c.top, cw, ch, Some(buf), 0, 0, SRCCOPY);
        SelectObject(buf, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(buf);
    }
    let _ = EndPaint(p.hwnd, &ps);
}

// A 1 px light edge just outside `r` and a dark one outside that
unsafe fn edge(dc: HDC, r: [i32; 4]) {
    for (grow, color) in [(1, EDGE_LIGHT), (2, EDGE_DARK)] {
        let brush = CreateSolidBrush(color);
        let rc = RECT { left: r[0] - grow, top: r[1] - grow, right: r[2] + grow, bottom: r[3] + grow };
        FrameRect(dc, &rc, brush);
        let _ = DeleteObject(brush.into());
    }
}

// A label: the dark pill with its text centred, and with a color its swatch first
unsafe fn pill(dc: HDC, p: &Picker, r: [i32; 4], text: &str, swatch: Option<(u8, u8, u8)>) {
    let s = p.font_scale.max(1.0);
    let brush = CreateSolidBrush(LABEL_BG);
    let pen = CreatePen(PS_SOLID, 1, LABEL_EDGE);
    let (ob, op) = (SelectObject(dc, brush.into()), SelectObject(dc, pen.into()));
    let radius = (16.0 * s).round() as i32;
    let _ = RoundRect(dc, r[0], r[1], r[2], r[3], radius, radius);
    SelectObject(dc, ob);
    SelectObject(dc, op);
    let _ = DeleteObject(brush.into());
    let _ = DeleteObject(pen.into());
    let mut rc = RECT { left: r[0], top: r[1], right: r[2], bottom: r[3] };
    if let Some((red, green, blue)) = swatch {
        let side = (12.0 * s).round() as i32;
        let x = r[0] + (8.0 * s).round() as i32;
        let y = r[1] + (r[3] - r[1] - side) / 2;
        let fill = CreateSolidBrush(COLORREF(red as u32 | (green as u32) << 8 | (blue as u32) << 16));
        FillRect(dc, &RECT { left: x, top: y, right: x + side, bottom: y + side }, fill);
        let _ = DeleteObject(fill.into());
        let line = CreateSolidBrush(LABEL_EDGE);
        FrameRect(dc, &RECT { left: x, top: y, right: x + side, bottom: y + side }, line);
        let _ = DeleteObject(line.into());
        rc.left = x + side;
    }
    let old = SelectObject(dc, p.font.into());
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, LABEL_TEXT);
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(dc, &mut wide, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    SelectObject(dc, old);
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    // Every way a pick ends goes through finish, which gives the keyboard back while the picker still has it: once its
    // window is gone, the next one is Windows' choice. Read from the source: a test shares no foreground (T56).
    #[test]
    fn a_pick_gives_the_keyboard_back() {
        let src = include_str!("picker.rs");
        let body = |f: &str| {
            let s = &src[src.find(f).unwrap()..];
            &s[..s.find("\n}").unwrap()]
        };
        let (open, finish) = (body("unsafe fn make("), body("fn finish("));
        assert!(open.contains("back: GetForegroundWindow(),"), "recorded before the window shows");
        assert!(finish.find("let_go_foreground(p.hwnd, p.back)").unwrap() < finish.find("DestroyWindow(p.hwnd)").unwrap());
        assert_eq!(src[..src.find("mod tests").unwrap()].matches("DestroyWindow(").count(), 1, "no other way out");
    }

    // What opening costs on this PC (cargo test picker_cost -- --ignored --nocapture): the copy on the worker, then the
    // UI thread's part
    #[test]
    #[ignore]
    fn picker_cost() {
        for _ in 0..3 {
            let t = Instant::now();
            let frame = core::screen::grab_screens().unwrap();
            let grab = t.elapsed();
            let [l, tp, r, b] = frame.rect;
            let (w, h) = (r - l, b - tp);
            unsafe {
                let t = Instant::now();
                let bright = Canvas::on(&frame).unwrap();
                let (b, bits) = core::screen::dib(1, 1).unwrap();
                let black = Frame::new([0, 0, 1, 1], b, bits);
                let dim = Canvas::on(&black).unwrap();
                let ui = t.elapsed();
                // the first paint, the whole frame: copied, then dimmed (Region)
                let screen = windows::Win32::Graphics::Gdi::GetDC(None);
                let buf = CreateCompatibleDC(Some(screen));
                let bmp = CreateCompatibleBitmap(screen, w, h);
                let old = SelectObject(buf, bmp.into());
                let t = Instant::now();
                let _ = BitBlt(buf, 0, 0, w, h, Some(bright.dc), 0, 0, SRCCOPY);
                let copy = t.elapsed();
                let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: DIM, AlphaFormat: 0 };
                let _ = AlphaBlend(buf, 0, 0, w, h, dim.dc, 0, 0, 1, 1, blend);
                let paint = t.elapsed();
                SelectObject(buf, old);
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(buf);
                windows::Win32::Graphics::Gdi::ReleaseDC(None, screen);
                println!(
                    "{w}x{h}: worker {grab:?}, UI thread {ui:?}, first paint {copy:?} copied, {paint:?} with the dim; one copy of {} MB",
                    frame.bgra().len() >> 20
                );
                drop((dim, bright, black));
            }
        }
    }
}

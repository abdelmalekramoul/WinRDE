//! Borderless resizable QR popup window decoupled from transfer transport via `TransferHost`.
#![allow(unsafe_op_in_unsafe_fn)]
use std::{mem::size_of, ptr, result::Result::Ok, sync::{Arc, Once}};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute}, Gdi::*, GdiPlus::*},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::MARGINS,
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
        Shell::ShellExecuteW,
        WindowsAndMessaging::*,
    },
};
use winrust_common::{style::rgb, t, tf};
use crate::{desk_icons::{PX_PARGB, argb, draw_rounded_rect}, sh, ui, w};

pub const WM_QR_PENDING: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DPICHANGED: u32 = 0x02E0;
const SIZE_MINIMIZED_WP: usize = 1;
const TIMER_TOAST: usize = 2;

const MIN_W_DIP: i32 = 276;
const MIN_H_DIP: i32 = 380;
const DEF_W_DIP: i32 = 348;
const DEF_H_DIP: i32 = 472;

static QR_CLASS_REG: Once = Once::new();
static GDIP_INIT: Once = Once::new();

#[derive(Clone, Debug)]
pub struct NicEndpoint {
    pub label: String,
    pub url: String,
    pub qr_size: usize,
    pub qr_bits: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct SharePayload {
    pub badge: String,
    pub title: String,
    pub summary: String,
    pub nics: Vec<NicEndpoint>,
}

#[derive(Clone, Debug)]
pub struct PendingSummary {
    pub count: usize,
    pub headline: String,
    pub total_size: String,
}

/// Decoupled callback bridge between the QR popup UI and any transfer backend.
pub trait TransferHost: Send + Sync {
    fn attach_qr_window(&self, hwnd: isize);
    fn pending_summary(&self) -> Option<PendingSummary>;
    fn accept_pending(&self) -> Result<usize, String>;
    fn reject_pending(&self);
    fn shutdown(&self);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Btn { None, Min, Close, Nic, Copy, Open, Accept, Reject }

#[derive(Clone, Copy)]
struct Layout {
    min_btn: RECT,
    close_btn: RECT,
    badge: RECT,
    title: RECT,
    summary: RECT,
    qr_card: RECT,
    pending_card: Option<RECT>,
    pending_text: RECT,
    accept_btn: RECT,
    reject_btn: RECT,
    nic_pill: RECT,
    url_row: RECT,
    copy_btn: RECT,
    open_btn: RECT,
}

fn sc_dpi(v: i32, dpi: u32) -> i32 { ((v as f32) * (dpi as f32 / 96.0)).round() as i32 }
fn inside(r: RECT, x: i32, y: i32) -> bool { x >= r.left && x < r.right && y >= r.top && y < r.bottom }

fn compute_layout(w: i32, h: i32, dpi: u32, has_pending: bool) -> Layout {
    let s = |v: i32| sc_dpi(v, dpi);
    let pad = s(18);
    let (btn_w, btn_h, btn_gap, top_pad) = (s(30), s(26), s(6), s(12));
    let close_btn = RECT { left: w - top_pad - btn_w, top: top_pad, right: w - top_pad, bottom: top_pad + btn_h };
    let min_btn = RECT { left: close_btn.left - btn_gap - btn_w, top: top_pad, right: close_btn.left - btn_gap, bottom: top_pad + btn_h };

    let badge_h = s(22);
    let badge_w = (min_btn.left - pad - s(8)).max(s(80));
    let badge = RECT { left: pad, top: s(14), right: pad + badge_w, bottom: s(14) + badge_h };
    let title = RECT { left: pad, top: badge.bottom + s(9), right: w - pad, bottom: badge.bottom + s(32) };
    let summary = RECT { left: pad, top: title.bottom + s(2), right: w - pad, bottom: title.bottom + s(20) };

    let (act_h, act_gap, bottom_pad) = (s(34), s(8), s(16));
    let act_top = (h - bottom_pad - act_h).max(summary.bottom + s(70));
    let half_w = ((w - pad * 2 - act_gap) / 2).max(s(60));
    let copy_btn = RECT { left: pad, top: act_top, right: pad + half_w, bottom: act_top + act_h };
    let open_btn = RECT { left: copy_btn.right + act_gap, top: act_top, right: w - pad, bottom: act_top + act_h };

    let url_h = s(19);
    let url_row = RECT { left: pad, top: act_top - s(9) - url_h, right: w - pad, bottom: act_top - s(9) };

    let nic_h = s(26);
    let nic_pill = RECT { left: pad, top: url_row.top - s(6) - nic_h, right: w - pad, bottom: url_row.top - s(6) };

    let (pending_card, pending_text, accept_btn, reject_btn, qr_limit_bot) = if has_pending {
        let ph = s(64);
        let pc = RECT { left: pad, top: nic_pill.top - s(10) - ph, right: w - pad, bottom: nic_pill.top - s(10) };
        let pt = RECT { left: pc.left + s(10), top: pc.top + s(6), right: pc.right - s(10), bottom: pc.top + s(26) };
        let bh = s(26);
        let by = pc.bottom - s(8) - bh;
        let rej_w = s(64).min(((pc.right - pc.left) / 3).max(s(48)));
        let acc_r = RECT { left: pc.left + s(10), top: by, right: pc.right - s(10) - rej_w - s(6), bottom: by + bh };
        let rej_r = RECT { left: acc_r.right + s(6), top: by, right: pc.right - s(10), bottom: by + bh };
        (Some(pc), pt, acc_r, rej_r, pc.top - s(10))
    } else {
        let z = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        (None, z, z, z, nic_pill.top - s(12))
    };

    let qr_top = summary.bottom + s(10);
    let qr_bot = qr_limit_bot.max(qr_top + s(76));
    let avail_w = (w - pad * 2).max(s(76));
    let avail_h = (qr_bot - qr_top).max(s(76));
    let side = avail_w.min(avail_h);
    let qr_left = (w - side) / 2;
    let qr_y = qr_top + (avail_h - side) / 2;
    let qr_card = RECT { left: qr_left, top: qr_y, right: qr_left + side, bottom: qr_y + side };

    Layout { min_btn, close_btn, badge, title, summary, qr_card, pending_card, pending_text, accept_btn, reject_btn, nic_pill, url_row, copy_btn, open_btn }
}

fn hit_resize(x: i32, y: i32, w: i32, h: i32, dpi: u32) -> Option<isize> {
    let (e, c) = (sc_dpi(7, dpi), sc_dpi(14, dpi));
    let (left, right, top, bottom) = (x < e, x >= w - e, y < e, y >= h - e);
    if (x < c && y < c) || (left && top) { return Some(HTTOPLEFT as isize); }
    if (x >= w - c && y < c) || (right && top) { return Some(HTTOPRIGHT as isize); }
    if (x < c && y >= h - c) || (left && bottom) { return Some(HTBOTTOMLEFT as isize); }
    if (x >= w - c && y >= h - c) || (right && bottom) { return Some(HTBOTTOMRIGHT as isize); }
    if left { return Some(HTLEFT as isize); }
    if right { return Some(HTRIGHT as isize); }
    if top { return Some(HTTOP as isize); }
    if bottom { return Some(HTBOTTOM as isize); }
    None
}

struct QrState {
    payload: SharePayload,
    host: Arc<dyn TransferHost>,
    pending: Option<PendingSummary>,
    toast: Option<String>,
    nic_idx: usize,
    dpi: u32,
    w: i32,
    h: i32,
    hot: Btn,
    tracking: bool,
}

impl QrState {
    fn current_nic(&self) -> Option<&NicEndpoint> { self.payload.nics.get(self.nic_idx).or_else(|| self.payload.nics.first()) }
    fn layout(&self) -> Layout { compute_layout(self.w, self.h, self.dpi, self.pending.is_some()) }
    fn hit_btn(&self, x: i32, y: i32) -> Btn {
        let l = self.layout();
        if inside(l.close_btn, x, y) { return Btn::Close; }
        if inside(l.min_btn, x, y) { return Btn::Min; }
        if l.pending_card.is_some() {
            if inside(l.accept_btn, x, y) { return Btn::Accept; }
            if inside(l.reject_btn, x, y) { return Btn::Reject; }
        }
        if inside(l.copy_btn, x, y) { return Btn::Copy; }
        if inside(l.open_btn, x, y) { return Btn::Open; }
        if self.payload.nics.len() > 1 && inside(l.nic_pill, x, y) { return Btn::Nic; }
        Btn::None
    }
}

fn ensure_gdip() {
    GDIP_INIT.call_once(|| unsafe {
        let mut token = 0usize;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..std::mem::zeroed() };
        GdiplusStartup(&mut token, &input, ptr::null_mut());
    });
}

fn mix_color(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |sh: u32| -> u32 {
        let (ca, cb) = (((a >> sh) & 0xFF) as f32, ((b >> sh) & 0xFF) as f32);
        (ca + (cb - ca) * t).round().clamp(0.0, 255.0) as u32
    };
    ch(0) | (ch(8) << 8) | (ch(16) << 16)
}

unsafe fn apply_frame(h: HWND) {
    let dark = i32::from(!winrust_common::style::style().light());
    let round = if winrust_common::style::style().square() { 1 } else { 2 };
    let border = ui::pal().line as i32;
    DwmSetWindowAttribute(h, 20, &dark as *const _ as _, 4);
    DwmSetWindowAttribute(h, 33, &round as *const _ as _, 4);
    DwmSetWindowAttribute(h, 34, &border as *const _ as _, 4);
    let m = MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 };
    DwmExtendFrameIntoClientArea(h, &m);
}

unsafe fn draw_stroke_icon(g: *mut GpGraphics, r: RECT, close: bool, color: u32, stroke: f32) {
    let mut pen: *mut GpPen = ptr::null_mut();
    if GdipCreatePen1(color, stroke, UnitPixel, &mut pen) != 0 || pen.is_null() { return; }
    let cx = (r.left + r.right) as f32 * 0.5;
    let cy = (r.top + r.bottom) as f32 * 0.5;
    let half = ((r.bottom - r.top) as f32 * 0.20).max(3.5);
    if close {
        GdipDrawLine(g, pen, cx - half, cy - half, cx + half, cy + half);
        GdipDrawLine(g, pen, cx + half, cy - half, cx - half, cy + half);
    } else {
        GdipDrawLine(g, pen, cx - half, cy, cx + half, cy);
    }
    GdipDeletePen(pen);
}

unsafe fn draw_text_gdip(g: *mut GpGraphics, s: &str, r: RECT, px: f32, bold: bool, face: &str, color_argb: u32, align: StringAlignment, ellipsis: bool) {
    if (color_argb >> 24) == 0 || r.right <= r.left || r.bottom <= r.top { return; }
    let (mut fam, mut font, mut fmt, mut br) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
    if GdipCreateFontFamilyFromName(w(face).as_ptr(), ptr::null_mut(), &mut fam) != 0 || fam.is_null() { return; }
    let fstyle = if bold { FontStyleBold } else { FontStyleRegular };
    if GdipCreateFont(fam, px.max(8.0), fstyle, UnitPixel, &mut font) == 0 && !font.is_null() {
        if GdipCreateStringFormat(StringFormatFlagsNoWrap, 0, &mut fmt) == 0 && !fmt.is_null() {
            GdipSetStringFormatAlign(fmt, align);
            GdipSetStringFormatLineAlign(fmt, StringAlignmentCenter);
            if ellipsis { GdipSetStringFormatTrimming(fmt, StringTrimmingEllipsisCharacter); }
            if GdipCreateSolidFill(color_argb, &mut br) == 0 && !br.is_null() {
                let wide = w(s);
                let rf = RectF { X: r.left as f32, Y: r.top as f32, Width: (r.right - r.left) as f32, Height: (r.bottom - r.top) as f32 };
                GdipDrawString(g, wide.as_ptr(), wide.len() as i32 - 1, font, &rf, fmt, br as *mut GpBrush);
                GdipDeleteBrush(br as *mut GpBrush);
            }
            GdipDeleteStringFormat(fmt);
        }
        GdipDeleteFont(font);
    }
    GdipDeleteFontFamily(fam);
}

unsafe fn paint(h: HWND, st: &QrState) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(h, &mut ps);
    let (cw, ch) = (st.w.max(1), st.h.max(1));
    let mem = CreateCompatibleDC(hdc);
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: cw, biHeight: -ch, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB,
        ..std::mem::zeroed()
    };
    let mut bits: *mut std::ffi::c_void = ptr::null_mut();
    let bmp = CreateDIBSection(mem, &bi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
    if !bmp.is_null() && !bits.is_null() {
        let old = SelectObject(mem, bmp as HGDIOBJ);
        let pal = ui::pal();
        let light = winrust_common::style::style().light();
        let s = |v: i32| sc_dpi(v, st.dpi);
        let l = st.layout();

        std::slice::from_raw_parts_mut(bits as *mut u32, (cw * ch) as usize).fill(argb(255, pal.bg));

        let mut gpbmp: *mut GpBitmap = ptr::null_mut();
        if GdipCreateBitmapFromScan0(cw, ch, cw * 4, PX_PARGB, bits as *mut u8, &mut gpbmp) == 0 && !gpbmp.is_null() {
            let mut g: *mut GpGraphics = ptr::null_mut();
            if GdipGetImageGraphicsContext(gpbmp as *mut GpImage, &mut g) == 0 && !g.is_null() {
                GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
                GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
                GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);
                let face = ui::ui_face();

                // 1. Accent badge
                let badge_bg = argb(if light { 28 } else { 42 }, pal.accent);
                draw_rounded_rect(g, l.badge, (l.badge.bottom - l.badge.top) as f32 * 0.5, badge_bg, None);
                let badge_inner = RECT { left: l.badge.left + s(10), top: l.badge.top, right: l.badge.right - s(10), bottom: l.badge.bottom };
                draw_text_gdip(g, &st.payload.badge, badge_inner, s(11) as f32, true, face, argb(255, pal.accent), StringAlignmentNear, true);

                // 2. Always-visible crisp vector Minimize & Close buttons (works identically on Win10 & Win11)
                let stroke = (st.dpi as f32 / 96.0 * 1.4).max(1.2);
                let min_fill = if st.hot == Btn::Min { argb(255, pal.active) } else { argb(170, pal.hover) };
                let min_fg = if st.hot == Btn::Min { argb(255, pal.text) } else { argb(215, pal.dim) };
                draw_rounded_rect(g, l.min_btn, s(7) as f32, min_fill, Some((argb(140, pal.line), 1.0)));
                draw_stroke_icon(g, l.min_btn, false, min_fg, stroke);

                let (close_fill, close_fg, close_border) = if st.hot == Btn::Close {
                    (argb(255, rgb(232, 17, 35)), 0xFFFF_FFFF, None)
                } else {
                    (argb(170, pal.hover), argb(225, pal.dim), Some((argb(140, pal.line), 1.0)))
                };
                draw_rounded_rect(g, l.close_btn, s(7) as f32, close_fill, close_border);
                draw_stroke_icon(g, l.close_btn, true, close_fg, stroke);

                // 3. Title & summary
                draw_text_gdip(g, &st.payload.title, l.title, s(15) as f32, true, face, argb(255, pal.text), StringAlignmentNear, true);
                draw_text_gdip(g, &st.payload.summary, l.summary, s(12) as f32, false, face, argb(225, pal.dim), StringAlignmentNear, true);

                // 4. White rounded QR container + sharp integer-scaled modules
                let card_border = if light { Some((argb(255, pal.line), 1.0)) } else { Some((argb(40, 0x00FF_FFFF), 1.0)) };
                draw_rounded_rect(g, l.qr_card, s(14) as f32, 0xFFFF_FFFF, card_border);
                if let Some(nic) = st.current_nic() {
                    if nic.qr_size > 0 && nic.qr_bits.len() == nic.qr_size * nic.qr_size {
                        let card_side = (l.qr_card.right - l.qr_card.left).min(l.qr_card.bottom - l.qr_card.top);
                        let quiet = s(12).max(card_side / 14);
                        let inner = (card_side - quiet * 2).max(nic.qr_size as i32);
                        let cell = (inner / nic.qr_size as i32).max(1);
                        let total = cell * nic.qr_size as i32;
                        let (ox, oy) = (l.qr_card.left + (card_side - total) / 2, l.qr_card.top + (card_side - total) / 2);
                        let px_buf = std::slice::from_raw_parts_mut(bits as *mut u32, (cw * ch) as usize);
                        for r in 0..nic.qr_size {
                            let row_off = r * nic.qr_size;
                            for c in 0..nic.qr_size {
                                if nic.qr_bits[row_off + c] != 0 {
                                    let (x0, y0) = ((ox + c as i32 * cell).clamp(0, cw), (oy + r as i32 * cell).clamp(0, ch));
                                    let (x1, y1) = ((x0 + cell).clamp(0, cw), (y0 + cell).clamp(0, ch));
                                    for py in y0..y1 {
                                        let dst = (py * cw) as usize;
                                        for px in x0..x1 { px_buf[dst + px as usize] = 0xFF11_1318; }
                                    }
                                }
                            }
                        }
                    }
                }

                // 5. Pending incoming upload confirmation banner (shown only when remote uploads wait for PC approval)
                if let (Some(pc), Some(pend)) = (l.pending_card, &st.pending) {
                    let ok_col = rgb(40, 175, 96);
                    let card_bg = argb(if light { 22 } else { 36 }, ok_col);
                    draw_rounded_rect(g, pc, s(10) as f32, card_bg, Some((argb(140, ok_col), 1.0)));
                    let line = format!("↓ {} ({})", pend.headline, pend.total_size);
                    draw_text_gdip(g, &line, l.pending_text, s(12) as f32, true, face, argb(255, pal.text), StringAlignmentNear, true);

                    let acc_col = if st.hot == Btn::Accept { mix_color(ok_col, 0x00FF_FFFF, 0.14) } else { ok_col };
                    draw_rounded_rect(g, l.accept_btn, s(7) as f32, argb(255, acc_col), None);
                    let acc_lbl = if pend.count > 1 {
                        tf!("Сохранить ({})", "Save ({})", ja: "保存 ({})", pt: "Salvar ({})", zh: "保存 ({})", es: "Guardar ({})", de: "Speichern ({})", fr: "Enregistrer ({})", tr: "Kaydet ({})", tw: "儲存 ({})", ko: "저장 ({})", pend.count)
                    } else {
                        t!("Сохранить", "Save", ja: "保存", pt: "Salvar", zh: "保存", es: "Guardar", de: "Speichern", fr: "Enregistrer", tr: "Kaydet", tw: "儲存", ko: "저장").into()
                    };
                    draw_text_gdip(g, &acc_lbl, l.accept_btn, s(11) as f32, true, face, 0xFFFF_FFFF, StringAlignmentCenter, true);

                    let rej_bg = if st.hot == Btn::Reject { argb(255, rgb(210, 48, 64)) } else { argb(255, pal.hover) };
                    let rej_fg = if st.hot == Btn::Reject { 0xFFFF_FFFF } else { argb(235, pal.text) };
                    draw_rounded_rect(g, l.reject_btn, s(7) as f32, rej_bg, Some((argb(180, pal.line), 1.0)));
                    let rej_lbl = t!("Отклонить", "Reject", ja: "拒否", pt: "Recusar", zh: "拒绝", es: "Rechazar", de: "Ablehnen", fr: "Refuser", tr: "Reddet", tw: "拒絕", ko: "거절");
                    draw_text_gdip(g, rej_lbl, l.reject_btn, s(11) as f32, false, face, rej_fg, StringAlignmentCenter, true);
                }

                // 6. NIC selector pill & URL preview
                if let Some(nic) = st.current_nic() {
                    let multi = st.payload.nics.len() > 1;
                    let nic_bg = if multi && st.hot == Btn::Nic { pal.active } else { mix_color(pal.bg, pal.text, if light { 0.05 } else { 0.06 }) };
                    draw_rounded_rect(g, l.nic_pill, s(8) as f32, argb(255, nic_bg), Some((argb(180, pal.line), 1.0)));
                    let lbl = if multi { format!("⇄  {} ({}/{})", nic.label, st.nic_idx + 1, st.payload.nics.len()) } else { nic.label.clone() };
                    let nic_r = RECT { left: l.nic_pill.left + s(10), top: l.nic_pill.top, right: l.nic_pill.right - s(10), bottom: l.nic_pill.bottom };
                    draw_text_gdip(g, &lbl, nic_r, s(11) as f32, false, face, argb(235, pal.text), StringAlignmentCenter, true);
                    draw_text_gdip(g, &nic.url, l.url_row, s(11) as f32, false, face, argb(210, pal.dim), StringAlignmentCenter, true);
                }

                // 7. Bottom action buttons: Copy Link (or status toast) & Open Page
                let copy_col = if st.toast.is_some() {
                    rgb(40, 175, 96)
                } else if st.hot == Btn::Copy {
                    mix_color(pal.accent, 0x00FF_FFFF, 0.14)
                } else {
                    pal.accent
                };
                draw_rounded_rect(g, l.copy_btn, s(9) as f32, argb(255, copy_col), None);
                let copy_default = t!("Копировать", "Copy", ja: "コピー", pt: "Copiar", zh: "复制", es: "Copiar", de: "Kopieren", fr: "Copier", tr: "Kopyala", tw: "複製", ko: "복사");
                let copy_lbl = st.toast.as_deref().unwrap_or(copy_default);
                draw_text_gdip(g, copy_lbl, l.copy_btn, s(12) as f32, true, face, 0xFFFF_FFFF, StringAlignmentCenter, true);

                let open_bg = if st.hot == Btn::Open { pal.active } else { pal.hover };
                draw_rounded_rect(g, l.open_btn, s(9) as f32, argb(255, open_bg), Some((argb(220, pal.line), 1.0)));
                let open_lbl = t!("Открыть", "Open", ja: "開く", pt: "Abrir", zh: "打开", es: "Abrir", de: "Öffnen", fr: "Ouvrir", tr: "Aç", tw: "開啟", ko: "열기");
                draw_text_gdip(g, open_lbl, l.open_btn, s(12) as f32, false, face, argb(245, pal.text), StringAlignmentCenter, true);

                // 8. Subtle 1px inner border
                draw_rounded_rect(g, RECT { left: 0, top: 0, right: cw - 1, bottom: ch - 1 }, s(8) as f32, 0, Some((argb(180, pal.line), 1.0)));

                GdipDeleteGraphics(g);
            }
            GdipDisposeImage(gpbmp as *mut GpImage);
        }

        BitBlt(hdc, 0, 0, cw, ch, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
    }
    DeleteDC(mem);
    EndPaint(h, &ps);
}

unsafe fn set_toast(h: HWND, st: &mut QrState, msg: String) {
    st.toast = Some(msg);
    SetTimer(h, TIMER_TOAST, 1800, None);
    InvalidateRect(h, ptr::null(), 0);
}

unsafe extern "system" fn wnd_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == WM_NCCREATE {
        let cs = &*(lp as *const CREATESTRUCTW);
        SetWindowLongPtrW(h, GWLP_USERDATA, cs.lpCreateParams as isize);
        return 1;
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut QrState;
    if ptr.is_null() { return DefWindowProcW(h, m, wp, lp); }
    let st = &mut *ptr;

    match m {
        WM_NCCALCSIZE if wp != 0 => 0,
        WM_ERASEBKGND => 1,
        WM_GETMINMAXINFO => {
            let mm = &mut *(lp as *mut MINMAXINFO);
            mm.ptMinTrackSize.x = sc_dpi(MIN_W_DIP, st.dpi);
            mm.ptMinTrackSize.y = sc_dpi(MIN_H_DIP, st.dpi);
            0
        }
        WM_SIZE if wp != SIZE_MINIMIZED_WP => {
            st.w = (lp & 0xFFFF) as i16 as i32;
            st.h = ((lp >> 16) & 0xFFFF) as i16 as i32;
            InvalidateRect(h, ptr::null(), 0);
            0
        }
        WM_DPICHANGED => {
            st.dpi = ((wp & 0xFFFF) as u32).max(96);
            let r = &*(lp as *const RECT);
            SetWindowPos(h, ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            InvalidateRect(h, ptr::null(), 0);
            0
        }
        WM_QR_PENDING => {
            let prev = st.pending.as_ref().map_or(0, |p| p.count);
            st.pending = st.host.pending_summary();
            if st.pending.as_ref().is_some_and(|p| p.count > prev) && GetForegroundWindow() != h {
                let fi = FLASHWINFO { cbSize: size_of::<FLASHWINFO>() as u32, hwnd: h, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 3, dwTimeout: 0 };
                FlashWindowEx(&fi);
            }
            InvalidateRect(h, ptr::null(), 0);
            0
        }
        WM_NCHITTEST => {
            let mut pt = POINT { x: (lp & 0xFFFF) as i16 as i32, y: ((lp >> 16) & 0xFFFF) as i16 as i32 };
            ScreenToClient(h, &mut pt);
            if IsZoomed(h) == 0 {
                if let Some(edge) = hit_resize(pt.x, pt.y, st.w, st.h, st.dpi) { return edge; }
            }
            if st.hit_btn(pt.x, pt.y) != Btn::None { return HTCLIENT as isize; }
            HTCAPTION as isize
        }
        WM_MOUSEMOVE => {
            if !st.tracking {
                let mut tme = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                if TrackMouseEvent(&mut tme) != 0 { st.tracking = true; }
            }
            let new_hot = st.hit_btn((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
            if new_hot != st.hot { st.hot = new_hot; InvalidateRect(h, ptr::null(), 0); }
            0
        }
        WM_MOUSELEAVE => {
            st.tracking = false;
            if st.hot != Btn::None { st.hot = Btn::None; InvalidateRect(h, ptr::null(), 0); }
            0
        }
        WM_SETCURSOR if (lp & 0xFFFF) as u32 == HTCLIENT => {
            let mut pt = POINT::default();
            GetCursorPos(&mut pt);
            ScreenToClient(h, &mut pt);
            let cur = if st.hit_btn(pt.x, pt.y) != Btn::None { IDC_HAND } else { IDC_ARROW };
            SetCursor(LoadCursorW(ptr::null_mut(), cur));
            1
        }
        WM_LBUTTONUP => {
            match st.hit_btn((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32) {
                Btn::Close => { DestroyWindow(h); }
                Btn::Min => { ShowWindow(h, SW_MINIMIZE); }
                Btn::Accept => {
                    match st.host.accept_pending() {
                        Ok(n) if n > 0 => {
                            st.pending = st.host.pending_summary();
                            let msg = tf!("Сохранено ({})", "Saved ({})", ja: "保存済み ({})", pt: "Salvo ({})", zh: "已保存 ({})", es: "Guardado ({})", de: "Gespeichert ({})", fr: "Enregistré ({})", tr: "Kaydedildi ({})", tw: "已儲存 ({})", ko: "저장됨 ({})", n);
                            set_toast(h, st, msg);
                        }
                        Ok(_) => { st.pending = st.host.pending_summary(); InvalidateRect(h, ptr::null(), 0); }
                        Err(e) => { MessageBoxW(h, w(&e).as_ptr(), w("WinRust Explorer").as_ptr(), MB_ICONWARNING); }
                    }
                }
                Btn::Reject => {
                    st.host.reject_pending();
                    st.pending = st.host.pending_summary();
                    InvalidateRect(h, ptr::null(), 0);
                }
                Btn::Nic if st.payload.nics.len() > 1 => {
                    st.nic_idx = (st.nic_idx + 1) % st.payload.nics.len();
                    InvalidateRect(h, ptr::null(), 0);
                }
                Btn::Copy => {
                    if let Some(nic) = st.current_nic() {
                        if sh::clip_text(h, &nic.url).is_ok() {
                            let msg = t!("Скопировано", "Copied", ja: "コピー済み", pt: "Copiado", zh: "已复制", es: "Copiado", de: "Kopiert", fr: "Copié", tr: "Kopyalandı", tw: "已複製", ko: "복사됨").into();
                            set_toast(h, st, msg);
                        }
                    }
                }
                Btn::Open => {
                    if let Some(nic) = st.current_nic() {
                        let verb = w("open");
                        let url = w(&nic.url);
                        ShellExecuteW(h, verb.as_ptr(), url.as_ptr(), ptr::null(), ptr::null(), SW_SHOWNORMAL);
                    }
                }
                _ => {}
            }
            0
        }
        WM_KEYDOWN if wp == 0x1B => { DestroyWindow(h); 0 }
        WM_TIMER if wp == TIMER_TOAST => {
            KillTimer(h, TIMER_TOAST);
            st.toast = None;
            InvalidateRect(h, ptr::null(), 0);
            0
        }
        WM_PAINT => { paint(h, st); 0 }
        WM_NCDESTROY => {
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
            let boxed = Box::from_raw(ptr);
            let host = boxed.host;
            host.attach_qr_window(0); // stop PostMessageW before window handle can be recycled
            std::thread::spawn(move || host.shutdown());
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(h, m, wp, lp),
    }
}

/// Opens the borderless resizable QR popup on its own lightweight UI thread.
pub fn open(payload: SharePayload, host: Arc<dyn TransferHost>) {
    let _ = std::thread::Builder::new().name("rx-share-qr".into()).spawn(move || unsafe {
        ensure_gdip();
        let inst = GetModuleHandleW(ptr::null());
        let cls = w("RxShareQrCard");
        QR_CLASS_REG.call_once(|| {
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: inst,
                hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
                lpszClassName: cls.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
        });

        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        let area = if GetMonitorInfoW(mon, &mut mi) != 0 { mi.rcWork } else { RECT { left: 0, top: 0, right: 1280, bottom: 800 } };

        let init_dpi = {
            let dc = GetDC(ptr::null_mut());
            let d = GetDeviceCaps(dc, LOGPIXELSX as i32).max(96) as u32;
            ReleaseDC(ptr::null_mut(), dc);
            d
        };
        let (win_w, win_h) = (sc_dpi(DEF_W_DIP, init_dpi), sc_dpi(DEF_H_DIP, init_dpi));
        let (x, y) = (area.left + ((area.right - area.left) - win_w) / 2, area.top + ((area.bottom - area.top) - win_h) / 2);

        let title_bar = format!("WinRust Share - {}", payload.title);
        let host_attach = Arc::clone(&host);
        let state = Box::new(QrState {
            payload, host, pending: None, toast: None, nic_idx: 0, dpi: init_dpi, w: win_w, h: win_h, hot: Btn::None, tracking: false,
        });
        let raw = Box::into_raw(state);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW, cls.as_ptr(), w(&title_bar).as_ptr(),
            WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
            x, y, win_w, win_h, ptr::null_mut(), ptr::null_mut(), inst, raw as _,
        );
        if hwnd.is_null() {
            host_attach.shutdown();
            drop(Box::from_raw(raw));
            return;
        }
        host_attach.attach_qr_window(hwnd as isize);
        (&mut *raw).pending = host_attach.pending_summary();
        let actual_dpi = GetDpiForWindow(hwnd);
        if actual_dpi >= 96 && actual_dpi != init_dpi {
            let st = &mut *raw;
            st.dpi = actual_dpi;
            let (nw, nh) = (sc_dpi(DEF_W_DIP, actual_dpi), sc_dpi(DEF_H_DIP, actual_dpi));
            let (nx, ny) = (area.left + ((area.right - area.left) - nw) / 2, area.top + ((area.bottom - area.top) - nh) / 2);
            SetWindowPos(hwnd, ptr::null_mut(), nx, ny, nw, nh, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        apply_frame(hwnd);
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
        UpdateWindow(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_stays_ordered_with_and_without_pending_banner() {
        for pending in [false, true] {
            for (w, h, dpi) in [(276, 380, 96), (348, 472, 96), (520, 680, 144)] {
                let l = compute_layout(w, h, dpi, pending);
                assert!(l.min_btn.right < l.close_btn.left);
                assert!(l.badge.right < l.min_btn.left);
                assert_eq!(l.qr_card.right - l.qr_card.left, l.qr_card.bottom - l.qr_card.top);
                assert!(l.qr_card.top >= l.summary.bottom);
                if let Some(pc) = l.pending_card {
                    assert!(l.qr_card.bottom <= pc.top);
                    assert!(pc.bottom <= l.nic_pill.top);
                    assert!(l.accept_btn.right < l.reject_btn.left);
                } else {
                    assert!(l.qr_card.bottom <= l.nic_pill.top);
                }
                assert!(l.copy_btn.right < l.open_btn.left);
            }
        }
    }

    #[test]
    fn resize_hit_test_detects_all_edges_and_corners() {
        assert_eq!(hit_resize(2, 2, 348, 472, 96), Some(HTTOPLEFT as isize));
        assert_eq!(hit_resize(344, 3, 348, 472, 96), Some(HTTOPRIGHT as isize));
        assert_eq!(hit_resize(3, 468, 348, 472, 96), Some(HTBOTTOMLEFT as isize));
        assert_eq!(hit_resize(345, 468, 348, 472, 96), Some(HTBOTTOMRIGHT as isize));
        assert_eq!(hit_resize(2, 200, 348, 472, 96), Some(HTLEFT as isize));
        assert_eq!(hit_resize(346, 200, 348, 472, 96), Some(HTRIGHT as isize));
        assert_eq!(hit_resize(170, 2, 348, 472, 96), Some(HTTOP as isize));
        assert_eq!(hit_resize(170, 470, 348, 472, 96), Some(HTBOTTOM as isize));
        assert_eq!(hit_resize(170, 200, 348, 472, 96), None);
    }
}

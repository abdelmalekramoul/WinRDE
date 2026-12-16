//! topbar flyouts: drawing the flyouts.
//! (split out of fly.rs; shares its items through `super::*`).

mod pages;
use pages::*;
use super::*;

/// A raised rounded surface: a hairline edge (a soft shadow on the light style) around `base`.
pub(super) unsafe fn surface(dc: HDC, rc: RECT, base: u32, rad: i32) {
    let light = style().light();
    if light {
        fill(dc, RECT { top: rc.top + sc(1), bottom: rc.bottom + sc(2), ..rc }, mix(pal().bg, pal().dim, 0.16), rad);
    }
    fill(dc, rc, if light { mix(pal().bg, pal().line, 0.9) } else { mix(base, pal().text, 0.07) }, rad);
    fill(dc, RECT { left: rc.left + 1, top: rc.top + 1, right: rc.right - 1, bottom: rc.bottom - 1 }, base, rad - 2);
}

/// The hairline edge of a card: the light style draws a line, the dark one lifts the base a little.
pub(super) fn edge(base: u32) -> u32 {
    if style().light() { mix(pal().bg, pal().line, 0.9) } else { mix(base, pal().text, 0.07) }
}

/// A raised rounded surface with an explicit edge: the tiles of the quick panel turn their edge accent-coloured
/// when the switch is on.
pub(super) unsafe fn panel(dc: HDC, rc: RECT, base: u32, edge: u32, rad: i32) {
    if style().light() {
        fill(dc, RECT { top: rc.top + sc(1), bottom: rc.bottom + sc(2), ..rc }, mix(pal().bg, pal().dim, 0.16), rad);
    }
    fill(dc, rc, edge, rad);
    fill(dc, inset(rc, 1), base, (rad - 2).max(2));
}

pub(super) fn inset(rc: RECT, d: i32) -> RECT {
    RECT { left: rc.left + d, top: rc.top + d, right: rc.right - d, bottom: rc.bottom - d }
}

/// Fills a rounded rect with a semi-transparent ARGB colour through GDI+ (used for overlays and drag highlights).
pub(super) unsafe fn fill_alpha(dc: HDC, rc: RECT, argb: u32, rad: i32) {
    fill_outline_alpha(dc, rc, argb, 0, 0.0, rad);
}

/// Fills and/or outlines a rounded rect with semi-transparent ARGB colours through GDI+.
pub(super) unsafe fn fill_outline_alpha(dc: HDC, rc: RECT, fill_argb: u32, stroke_argb: u32, stroke_w: f32, rad: i32) {
    let rad = if style().square() { 0 } else { rad };
    let (w, h) = ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let mut g: *mut GpGraphics = null_mut();
    if GdipCreateFromHDC(dc, &mut g) != 0 || g.is_null() {
        return;
    }
    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
    GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
    let (x, y, d) = (rc.left as f32, rc.top as f32, (rad as f32).min(w).min(h).max(1.0));
    let mut path: *mut GpPath = null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    if fill_argb != 0 {
        let mut br: *mut GpSolidFill = null_mut();
        GdipCreateSolidFill(fill_argb, &mut br);
        GdipFillPath(g, br as *mut GpBrush, path);
        GdipDeleteBrush(br as *mut GpBrush);
    }
    if stroke_argb != 0 && stroke_w > 0.0 {
        let mut pen: *mut GpPen = null_mut();
        GdipCreatePen1(stroke_argb, stroke_w, UnitPixel, &mut pen);
        windows_sys::Win32::Graphics::GdiPlus::GdipDrawPath(g, pen, path);
        GdipDeletePen(pen);
    }
    GdipDeletePath(path);
    GdipDeleteGraphics(g);
}

pub(super) unsafe fn paint(hw: HWND, k: Kind) {
    let mut ps: PAINTSTRUCT = zeroed();
    let wdc = BeginPaint(hw, &mut ps);
    let mut cr: RECT = zeroed();
    GetClientRect(hw, &mut cr);
    BUSY.set(false);
    let (dc, bmp) = (CreateCompatibleDC(wdc), CreateCompatibleBitmap(wdc, cr.right, cr.bottom));
    let old = SelectObject(dc, bmp);
    // Plain GDI FillRect for the window interior (window region already clips corners) + 1px GDI+ hairline stroke.
    fill(dc, cr, pal().bg, 0);
    let edge_c = if style().light() { mix(pal().bg, pal().dim, 0.3) } else { mix(pal().bg, pal().text, 0.12) };
    let edge_rgb = (edge_c & 255) << 16 | (edge_c & 0xFF00) | (edge_c >> 16 & 255);
    fill_outline_alpha(dc, RECT { left: 0, top: 0, right: cr.right - 1, bottom: cr.bottom - 1 }, 0, 0xFF00_0000 | edge_rgb, 1.0, sc(16));
    winrust_common::style::backdrop(dc, inset(cr, 1), sc(100) as f32 / 100.0);
    SetBkMode(dc, TRANSPARENT as i32);
    let (face, gface) = (wide(ui_face()), wide(winrust_common::style::icon_face()));
    let font = |f: &[u16], px: i32, wt: i32| CreateFontW(-sc(px), 0, 0, 0, wt, 0, 0, 0, 1, 0, 0, 5, 0, f.as_ptr());
    let (f_txt, f_small, f_glyph, f_title, f_big) = (font(&face, 13, 400), font(&face, 12, 400), font(&gface, 16, 400), font(&face, 15, 600), font(&face, 34, 600));
    let (f_semi, f_head, f_gs, f_label, f_tiny) = (font(&face, 13, 600), font(&face, 18, 700), font(&gface, 11, 400), font(&face, 12, 600), font(&face, 11, 400));
    let of = SelectObject(dc, f_txt);
    let (w, h) = size(k);
    // hover highlight that fades; the key is the element's position (flyout keys start at 1_000_000)

    match k {
        Kind::Quick => paint_quick(dc, k, w, h, f_txt, f_small, f_glyph, f_semi, f_gs, f_tiny),
        Kind::Cal => paint_cal(dc, w, f_txt, f_small, f_glyph, f_title, f_semi, f_gs, f_label),
        Kind::Wifi => paint_wifi(dc, k, w, f_txt, f_small, f_glyph, f_title, f_semi, f_gs),
        Kind::Menu => paint_menu(dc, k, w, f_txt, f_small, f_glyph, f_title, f_gs),
        Kind::Start => paint_start(dc, k, w, h, f_txt, f_small, f_glyph, f_semi, f_title, f_label),
    }

    BitBlt(wdc, 0, 0, cr.right, cr.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, of);
    for f in [f_txt, f_small, f_glyph, f_title, f_big, f_semi, f_head, f_gs, f_label, f_tiny] {
        DeleteObject(f);
    }
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    vsync_set(hw, BUSY.get());
    if k == Kind::Start && GROUP_RENAME.with_borrow(|r| r.is_some()) {
        SetTimer(hw, 7, 530, None);
    } else {
        KillTimer(hw, 7);
    }
    EndPaint(hw, &ps);
}

//! Menú del clic derecho, rosita estilo DDLC, dibujado a mano.
//!
//! Una sola ventana para toda la sesión (se crea la primera vez y luego solo se
//! muestra/esconde). La fuente y la imagen del menú existen SOLO mientras está
//! abierto: al cerrarlo se sueltan.

use crate::geom::Rect;
use crate::x11::{Res, Screens, X};
use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use std::time::{Duration, Instant};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
use x11rb::protocol::xproto::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Pirouette,
    Jump,
    Dance,
    TogglePause,
    UpdateGithub,
    UpdateZip,
    Quit,
}

struct Item {
    label: String,
    action: Option<Action>, // None = separador
    y: i32,
    h: i32,
}

pub struct Menu {
    win: Option<(Window, Gcontext)>,
    pub open: bool,
    items: Vec<Item>,
    hover: Option<usize>,
    font: Option<FontVec>,
    pix: Option<Pixmap>, // en orden B G R A
    w: i32,
    h: i32,
    opened_at: Instant,
    touched_at: Instant,
    pressed_inside: bool,
    pub want_trim: bool,
}

// Colores (los mismos de la paleta rosita de la 2.9), en orden B, G, R: tiny-skia
// pinta así directo en el formato que quiere X.
const BG: (u8, u8, u8) = (252, 250, 255);
const BORDER: (u8, u8, u8) = (208, 180, 242);
const TEXT: (u8, u8, u8) = (60, 40, 70);
const HILITE: (u8, u8, u8) = (190, 140, 255);
const SEP: (u8, u8, u8) = (226, 214, 240);

/// Si nadie lo toca en este tiempo, el menú se cierra solo: en Wayland un clic en
/// otra ventana no nos llega, y se quedaría abierto con el teclado de X agarrado y
/// la fuente en memoria.
const IDLE_CLOSE: Duration = Duration::from_secs(12);

// Teclas (códigos evdev, los que usa XWayland).
const KEY_ESC: u8 = 9;
const KEY_ENTER: u8 = 36;
const KEY_KP_ENTER: u8 = 104;
const KEY_UP: u8 = 111;
const KEY_DOWN: u8 = 116;

fn find_font() -> Option<FontVec> {
    let mut paths: Vec<String> = Vec::new();
    if let Ok(out) = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", "sans-serif:style=Regular"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    {
        let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !p.is_empty() {
            paths.push(p);
        }
    }
    for p in [
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/TTF/LiberationSans-Regular.ttf",
        "/usr/share/fonts/opentype/inter/Inter-Regular.otf",
    ] {
        paths.push(p.to_string());
    }
    for p in paths {
        if let Ok(bytes) = std::fs::read(&p) {
            if let Ok(f) = FontVec::try_from_vec_and_index(bytes, 0) {
                return Some(f);
            }
        }
    }
    None
}

fn text_width(font: &FontVec, px: f32, s: &str) -> f32 {
    let sf = font.as_scaled(PxScale::from(px));
    let mut w = 0.0;
    let mut prev = None;
    for ch in s.chars() {
        let id = sf.glyph_id(ch);
        if let Some(p) = prev {
            w += sf.kern(p, id);
        }
        w += sf.h_advance(id);
        prev = Some(id);
    }
    w
}

/// Escribe texto sobre el pixmap (premultiplicado), con antialiasing.
fn draw_text(pm: &mut Pixmap, font: &FontVec, px: f32, s: &str, x0: f32, baseline: f32, rgb: (u8, u8, u8)) {
    let sf = font.as_scaled(PxScale::from(px));
    let (pw, ph) = (pm.width() as i32, pm.height() as i32);
    let data = pm.data_mut();
    let mut x = x0;
    let mut prev = None;
    for ch in s.chars() {
        let id = sf.glyph_id(ch);
        if let Some(p) = prev {
            x += sf.kern(p, id);
        }
        let g = id.with_scale_and_position(PxScale::from(px), ab_glyph::point(x, baseline));
        x += sf.h_advance(id);
        prev = Some(id);
        let Some(og) = font.outline_glyph(g) else { continue };
        let b = og.px_bounds();
        og.draw(|gx, gy, c| {
            let (xx, yy) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
            if xx < 0 || yy < 0 || xx >= pw || yy >= ph {
                return;
            }
            let c = c.clamp(0.0, 1.0);
            let i = (yy * pw + xx) as usize * 4;
            let inv = 1.0 - c;
            let src = [rgb.0 as f32 * c, rgb.1 as f32 * c, rgb.2 as f32 * c, 255.0 * c];
            for k in 0..4 {
                data[i + k] = (src[k] + data[i + k] as f32 * inv).round().min(255.0) as u8;
            }
        });
    }
}

fn rounded(r: tiny_skia::Rect, rad: f32) -> Option<tiny_skia::Path> {
    let (l, t, rr, b) = (r.left(), r.top(), r.right(), r.bottom());
    let rad = rad.min(r.width() / 2.0).min(r.height() / 2.0);
    const K: f32 = 0.552_284_8; // aproximación de cuarto de círculo con Bézier
    let c = rad * K;
    let mut pb = PathBuilder::new();
    pb.move_to(l + rad, t);
    pb.line_to(rr - rad, t);
    pb.cubic_to(rr - rad + c, t, rr, t + rad - c, rr, t + rad);
    pb.line_to(rr, b - rad);
    pb.cubic_to(rr, b - rad + c, rr - rad + c, b, rr - rad, b);
    pb.line_to(l + rad, b);
    pb.cubic_to(l + rad - c, b, l, b - rad + c, l, b - rad);
    pb.line_to(l, t + rad);
    pb.cubic_to(l, t + rad - c, l + rad - c, t, l + rad, t);
    pb.close();
    pb.finish()
}

impl Menu {
    pub fn new() -> Menu {
        Menu {
            win: None,
            open: false,
            items: Vec::new(),
            hover: None,
            font: None,
            pix: None,
            w: 0,
            h: 0,
            opened_at: Instant::now(),
            touched_at: Instant::now(),
            pressed_inside: false,
            want_trim: false,
        }
    }

    pub fn window(&self) -> Option<Window> {
        self.win.map(|w| w.0)
    }

    fn px(dpr: f64) -> f32 {
        (14.0 * dpr) as f32
    }

    pub fn show(&mut self, x: &mut X, scr: &Screens, at: (i32, i32), paused: bool, version: &str) -> Res<()> {
        if self.open {
            self.close(x);
        }
        let Some(font) = find_font() else {
            eprintln!("natsuki-pet: no encontré ninguna fuente para el menú (instala noto-fonts)");
            return Ok(());
        };
        let d = x.dpr;
        let labels: [(&str, Option<Action>); 8] = [
            ("¡Pirueta!", Some(Action::Pirouette)),
            ("¡Salta!", Some(Action::Jump)),
            ("Bailar", Some(Action::Dance)),
            (if paused { "Reanudar paseos" } else { "Quedarse quieta" }, Some(Action::TogglePause)),
            ("", None),
            ("Actualizar desde GitHub", Some(Action::UpdateGithub)),
            ("Actualizar (zip en Descargas)", Some(Action::UpdateZip)),
            ("", Some(Action::Quit)),
        ];
        let quit = format!("Salir  ·  v{version}");
        let pad = (6.0 * d) as i32;
        let item_h = (28.0 * d) as i32;
        let sep_h = (9.0 * d) as i32;
        self.items.clear();
        let mut y = pad;
        let mut maxw = 0f32;
        for (label, action) in labels {
            let label = if action == Some(Action::Quit) { quit.clone() } else { label.to_string() };
            let h = if action.is_some() { item_h } else { sep_h };
            maxw = maxw.max(text_width(&font, Self::px(d), &label));
            self.items.push(Item { label, action, y, h });
            y += h;
        }
        self.w = ((maxw as f64 + 2.0 * 18.0 * d + 2.0 * pad as f64).ceil() as i32).max((190.0 * d) as i32);
        self.h = y + pad;
        self.font = Some(font);
        self.hover = None;
        self.pressed_inside = false;

        // Ventana (una sola, reutilizada) del tamaño de este menú.
        let (win, _) = match self.win {
            Some(w) => w,
            None => {
                let win = x.create_window(
                    self.w as u16,
                    self.h as u16,
                    EventMask::BUTTON_PRESS
                        | EventMask::BUTTON_RELEASE
                        | EventMask::POINTER_MOTION
                        | EventMask::KEY_PRESS
                        | EventMask::EXPOSURE,
                    "Natsuki (menú)",
                    true,
                )?;
                let gc = x.create_gc(win)?;
                x.set_cursor(win, x.cursor_arrow);
                self.win = Some((win, gc));
                (win, gc)
            }
        };
        // Que no se salga de la pantalla (si no cabe, se abre hacia el otro lado).
        let g = scr.nearest(at.0, at.1).geom;
        let mut mx = at.0;
        let mut my = at.1;
        if mx + self.w > g.right() + 1 {
            mx = (at.0 - self.w).max(g.left());
        }
        if my + self.h > g.bottom() + 1 {
            my = (at.1 - self.h).max(g.top());
        }
        x.conn.configure_window(
            win,
            &ConfigureWindowAux::new()
                .x(mx)
                .y(my)
                .width(self.w as u32)
                .height(self.h as u32)
                .stack_mode(StackMode::ABOVE),
        )?;
        self.pix = Pixmap::new(self.w as u32, self.h as u32);
        x.conn.map_window(win)?;
        self.open = true;
        self.opened_at = Instant::now();
        self.touched_at = self.opened_at;
        self.redraw(x);
        // Agarrar ratón y teclado: un clic fuera o Esc lo cierran.
        let mask = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION;
        let _ = x.conn.grab_pointer(false, win, mask, GrabMode::ASYNC, GrabMode::ASYNC, x11rb::NONE, x.cursor_arrow, x11rb::CURRENT_TIME);
        let _ = x.conn.grab_keyboard(false, win, x11rb::CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC);
        Ok(())
    }

    fn redraw(&mut self, x: &mut X) {
        let (Some(pm), Some(font), Some((win, gc))) = (self.pix.as_mut(), self.font.as_ref(), self.win) else { return };
        let d = x.dpr as f32;
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let mut paint = Paint::default();
        paint.anti_alias = true;
        let outer = tiny_skia::Rect::from_xywh(0.5, 0.5, self.w as f32 - 1.0, self.h as f32 - 1.0).unwrap();
        if let Some(p) = rounded(outer, 9.0 * d) {
            paint.set_color_rgba8(BG.0, BG.1, BG.2, 255);
            pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            paint.set_color_rgba8(BORDER.0, BORDER.1, BORDER.2, 255);
            pm.stroke_path(&p, &paint, &Stroke { width: d.max(1.0), ..Default::default() }, Transform::identity(), None);
        }
        let px = Self::px(x.dpr);
        let sf = font.as_scaled(PxScale::from(px));
        let (asc, desc) = (sf.ascent(), sf.descent());
        let inset = 5.0 * d;
        for (i, it) in self.items.iter().enumerate() {
            let (y, h) = (it.y as f32, it.h as f32);
            if it.action.is_none() {
                let r = tiny_skia::Rect::from_xywh(12.0 * d, y + h / 2.0 - 0.5 * d, self.w as f32 - 24.0 * d, d.max(1.0));
                if let Some(r) = r {
                    paint.set_color_rgba8(SEP.0, SEP.1, SEP.2, 255);
                    pm.fill_rect(r, &paint, Transform::identity(), None);
                }
                continue;
            }
            let hl = self.hover == Some(i);
            if hl {
                if let Some(r) = tiny_skia::Rect::from_xywh(inset, y + 1.0, self.w as f32 - 2.0 * inset, h - 2.0) {
                    if let Some(p) = rounded(r, 6.0 * d) {
                        paint.set_color_rgba8(HILITE.0, HILITE.1, HILITE.2, 255);
                        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                    }
                }
            }
            let baseline = (y + (h + asc + desc) / 2.0).round();
            let color = if hl { (255, 255, 255) } else { TEXT };
            draw_text(pm, font, px, &it.label, inset + 13.0 * d, baseline, color);
        }
        let (w, h) = (self.w, self.h);
        x.put_bytes(win, gc, pm.data(), w, Rect::new(0, 0, w, h));
    }

    pub fn expose(&mut self, x: &mut X) {
        if self.open {
            self.redraw(x);
        }
    }

    fn item_at(&self, ex: i16, ey: i16) -> Option<usize> {
        let (ex, ey) = (ex as i32, ey as i32);
        if ex < 0 || ex >= self.w || ey < 0 || ey >= self.h {
            return None;
        }
        self.items.iter().position(|it| it.action.is_some() && ey >= it.y && ey < it.y + it.h)
    }

    fn set_hover(&mut self, x: &mut X, h: Option<usize>) {
        if h != self.hover {
            self.hover = h;
            self.redraw(x);
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.open.then(|| self.touched_at + IDLE_CLOSE)
    }

    pub fn tick(&mut self, now: Instant, x: &mut X) {
        if self.next_deadline().is_some_and(|t| t <= now) {
            self.close(x);
        }
    }

    pub fn motion(&mut self, x: &mut X, ex: i16, ey: i16) {
        self.touched_at = Instant::now();
        let h = self.item_at(ex, ey);
        self.set_hover(x, h);
    }

    /// Devuelve la acción elegida, si la hubo.
    pub fn button(&mut self, x: &mut X, press: bool, ex: i16, ey: i16) -> Option<Action> {
        let inside = ex >= 0 && ey >= 0 && (ex as i32) < self.w && (ey as i32) < self.h;
        if press {
            if !inside {
                self.close(x); // clic fuera: se cierra
            } else {
                self.pressed_inside = true;
            }
            return None;
        }
        // Soltar: elige (pero no con el mismo clic derecho que lo abrió, a menos
        // que lo mantengas apretado y lo sueltes sobre una opción, como en Qt).
        if !self.pressed_inside && self.opened_at.elapsed() < Duration::from_millis(350) {
            return None;
        }
        let it = self.item_at(ex, ey)?;
        let a = self.items[it].action;
        self.close(x);
        a
    }

    pub fn key(&mut self, x: &mut X, code: u8) -> Option<Action> {
        self.touched_at = Instant::now();
        let actionable: Vec<usize> = (0..self.items.len()).filter(|&i| self.items[i].action.is_some()).collect();
        match code {
            KEY_ESC => {
                self.close(x);
                None
            }
            KEY_UP | KEY_DOWN => {
                let pos = self.hover.and_then(|h| actionable.iter().position(|&i| i == h));
                let n = actionable.len();
                let next = match (pos, code == KEY_DOWN) {
                    (None, true) => 0,
                    (None, false) => n - 1,
                    (Some(p), true) => (p + 1) % n,
                    (Some(p), false) => (p + n - 1) % n,
                };
                self.set_hover(x, Some(actionable[next]));
                None
            }
            KEY_ENTER | KEY_KP_ENTER => {
                let a = self.hover.and_then(|h| self.items[h].action);
                if a.is_some() {
                    self.close(x);
                }
                a
            }
            _ => None,
        }
    }

    pub fn close(&mut self, x: &mut X) {
        if !self.open {
            return;
        }
        self.open = false;
        let _ = x.conn.ungrab_pointer(x11rb::CURRENT_TIME);
        let _ = x.conn.ungrab_keyboard(x11rb::CURRENT_TIME);
        if let Some((win, _)) = self.win {
            let _ = x.conn.unmap_window(win);
        }
        // Soltar todo lo que solo hacía falta con el menú abierto.
        self.pix = None;
        self.font = None;
        self.items = Vec::new();
        self.want_trim = true;
    }
}

//! Natsuki: física y comportamiento portados de la 2.9 (que a su vez venían de
//! Teto Pet): saltitos con agachada/aplastado, brinco grande, pirueta, bailar,
//! agarrarla de donde le picas (pin de box2d) y aventarla.
//! El temporizador de animación solo corre mientras se mueve: 0 % de CPU quieta.

use crate::geom::{PointF, Rect, RectF, Rng};
use crate::physics::{Impact, Physics};
use crate::x11::{Res, Screens, X};
use std::time::{Duration, Instant};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Point, Transform};
use x11rb::protocol::xproto::{EventMask, Gcontext, Rectangle, Window};
use x11rb::protocol::xproto::ConnectionExt as _;

/// Si en tus imágenes Natsuki mira hacia el otro lado, cambia esto a false.
const SPRITE_FACES_LEFT: bool = true;
/// Píxeles con menos alfa que esto no cuentan: ni se ven ni se pueden agarrar.
const ALPHA_MIN: u8 = 40;
/// Doble clic: tiempo máximo entre los dos clics (ms), como Qt.
const DOUBLE_CLICK_MS: u32 = 400;

static POUT_PNG: &[u8] = include_bytes!("../sprites/pout.png");
static HAPPY_PNG: &[u8] = include_bytes!("../sprites/happy.png");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum St {
    Ground,
    Crouch,
    Air,
    Land,
    Phys, // agarrada o lanzada (box2d)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Spr {
    Pout,
    Happy,
}

/// Un golpe que debe soltar polvito (lo atiende la ventana del polvo).
#[derive(Clone, Copy)]
pub struct DustReq {
    pub at: PointF,
    pub normal: PointF,
    pub strength: f64,
}

pub struct Pet {
    pub win: Window,
    gc: Gcontext,
    pout: Tex,
    happy: Tex,
    sprite: Spr,
    frame: Vec<u32>, // cuadro actual, side × side (reutilizado, no se reserva cada vez)
    mask: Vec<Rectangle>,
    mask_bound: Rect,
    mask_is_box: bool,
    prev_box: Rect,
    last_drawn: Rect,
    win_pos: (i32, i32),
    region_buf: Vec<Rectangle>,
    runs_prev: Vec<(i32, i32)>,
    runs_cur: Vec<(i32, i32)>,
    pub mask_sets: u32,
    w: f64,
    h: f64,
    side: i32,
    /// Centro de Natsuki dentro de la ventana. Lleva medio pixel si hace falta para
    /// que, quieta, el sprite caiga exacto en la rejilla.
    cx: f64,
    cy: f64,
    k: f64, // escala física (altura del sprite / 160, como Teto)
    dpr: f64,
    calm: f64,
    interval: Duration,

    frame_next: Option<Instant>,
    clock: Instant,
    behavior_at: Option<Instant>,

    // estado físico (pies = x, y)
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    sx: f64,
    sy: f64,
    angle: f64,
    spin: f64,
    facing: i32,
    st: St,
    st_t: f64,
    hops_left: i32,
    hop_vx: f64,
    hop_vy: f64,
    hop_spin: f64,
    alternate: bool,

    // agarre (pin de box2d en el cursor)
    press_pos: PointF,
    press_time: Instant,
    press_st: St,
    press_x: f64,
    press_y: f64,
    drag_moved: bool,
    last_press: Option<(u32, i16, i16)>,
    grabbing_cursor: bool,

    phys: Physics,
    impacts: Vec<Impact>,
    sq: f64,
    sq_v: f64,
    sq_phi: f64,
    sq_pivot: PointF,
    pub paused: bool,
    panels: Vec<Rect>,

    // Lo que Natsuki le pide al resto de la app (se atiende después de cada evento).
    pub dust_out: Vec<DustReq>,
    pub menu_at: Option<(i32, i32)>,
    pub want_trim: bool,
}

// --- Sprites -----------------------------------------------------------------

/// Carga el PNG, le recorta el borde transparente (para que los pies toquen el
/// piso) y lo deja escalado (premultiplicado, que es lo más rápido de pintar).
fn load_sprite(png: &[u8], scale: f64) -> Res<Pixmap> {
    let src = Pixmap::decode_png(png)?;
    let (w, h) = (src.width() as i32, src.height() as i32);
    let (mut minx, mut miny, mut maxx, mut maxy) = (w, h, -1, -1);
    for y in 0..h {
        for x in 0..w {
            if src.pixel(x as u32, y as u32).is_some_and(|p| p.alpha() > 8) {
                minx = minx.min(x);
                maxx = maxx.max(x);
                miny = miny.min(y);
                maxy = maxy.max(y);
            }
        }
    }
    let src = if maxx >= 0 {
        let r = tiny_skia::IntRect::from_xywh(minx, miny, (maxx - minx + 1) as u32, (maxy - miny + 1) as u32).unwrap();
        src.clone_rect(r).ok_or("no se pudo recortar el sprite")?
    } else {
        src
    };
    let tw = ((src.width() as f64 * scale).round() as u32).max(1);
    let th = ((src.height() as f64 * scale).round() as u32).max(1);
    // Mantener proporción (KeepAspectRatio): el lado que limita manda.
    let f = (tw as f64 / src.width() as f64).min(th as f64 / src.height() as f64);
    let (tw, th) = (
        ((src.width() as f64 * f).round() as u32).max(1),
        ((src.height() as f64 * f).round() as u32).max(1),
    );
    if tw == src.width() && th == src.height() {
        return Ok(src);
    }
    if tw <= src.width() && th <= src.height() {
        Ok(area_downscale(&src, tw, th))
    } else {
        let mut out = Pixmap::new(tw, th).ok_or("sprite demasiado grande")?;
        let t = Transform::from_scale(tw as f32 / src.width() as f32, th as f32 / src.height() as f32);
        out.draw_pixmap(0, 0, src.as_ref(), &PixmapPaint { quality: FilterQuality::Bicubic, ..Default::default() }, t, None);
        Ok(out)
    }
}

/// Reducción por promedio de área (como Qt::SmoothTransformation al achicar).
fn area_downscale(src: &Pixmap, tw: u32, th: u32) -> Pixmap {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let (tw, th) = (tw as usize, th as usize);
    // Pesos de una dimensión: para cada destino, (origen, peso).
    let weights = |s: usize, t: usize| -> Vec<Vec<(usize, f32)>> {
        let f = s as f64 / t as f64;
        (0..t)
            .map(|i| {
                let (a, b) = (i as f64 * f, (i + 1) as f64 * f);
                let mut v = Vec::new();
                let mut j = a.floor() as usize;
                while (j as f64) < b && j < s {
                    let w = ((j + 1) as f64).min(b) - (j as f64).max(a);
                    if w > 0.0 {
                        v.push((j, (w / f) as f32));
                    }
                    j += 1;
                }
                v
            })
            .collect()
    };
    let wx = weights(sw, tw);
    let wy = weights(sh, th);
    let data = src.data();
    let mut tmp = vec![[0f32; 4]; tw * sh];
    for y in 0..sh {
        for (x, ws) in wx.iter().enumerate() {
            let mut acc = [0f32; 4];
            for &(sx, w) in ws {
                let p = &data[(y * sw + sx) * 4..(y * sw + sx) * 4 + 4];
                for c in 0..4 {
                    acc[c] += p[c] as f32 * w;
                }
            }
            tmp[y * tw + x] = acc;
        }
    }
    let mut out = Pixmap::new(tw as u32, th as u32).unwrap();
    let od = out.data_mut();
    for (y, ws) in wy.iter().enumerate() {
        for x in 0..tw {
            let mut acc = [0f32; 4];
            for &(sy, w) in ws {
                let p = tmp[sy * tw + x];
                for c in 0..4 {
                    acc[c] += p[c] * w;
                }
            }
            let a = acc[3].round().clamp(0.0, 255.0);
            for c in 0..3 {
                // premultiplicado: el color nunca puede pasarse del alfa
                od[(y * tw + x) * 4 + c] = acc[c].round().clamp(0.0, a) as u8;
            }
            od[(y * tw + x) * 4 + 3] = a as u8;
        }
    }
    out
}

/// Sprite listo para dibujar rápido: pixeles u32 en el orden de X (B G R A) con un
/// borde transparente de 1 px alrededor (así el ciclo interno no tiene que revisar
/// los límites). Es la ÚNICA copia del sprite que se queda en memoria.
struct Tex {
    w: i32,
    h: i32,
    stride: usize, // w + 2
    px: Vec<u32>,
}

impl Tex {
    fn new(p: &Pixmap) -> Tex {
        let (w, h) = (p.width() as i32, p.height() as i32);
        let stride = w as usize + 2;
        let mut px = vec![0u32; stride * (h as usize + 2)];
        for (y, row) in p.data().chunks_exact(w as usize * 4).enumerate() {
            for (x, c) in row.chunks_exact(4).enumerate() {
                px[(y + 1) * stride + x + 1] = u32::from_le_bytes([c[2], c[1], c[0], c[3]]);
            }
        }
        Tex { w, h, stride, px }
    }

    /// Fila `y` del sprite, sin el borde.
    fn row(&self, y: i32) -> &[u32] {
        let s = (y as usize + 1) * self.stride + 1;
        &self.px[s..s + self.w as usize]
    }
}

/// Copia el sprite tal cual (o en espejo) en (ox, oy): sin filtro, pixel por pixel.
fn blit_copy(dst: &mut [u32], dst_w: i32, src: &Tex, ox: i32, oy: i32, mirror: bool) {
    let dst_h = dst.len() as i32 / dst_w;
    let (x0, x1) = (ox.max(0), (ox + src.w).min(dst_w));
    if x0 >= x1 {
        return;
    }
    for y in oy.max(0)..(oy + src.h).min(dst_h) {
        let row = src.row(y - oy);
        let out = &mut dst[(y * dst_w + x0) as usize..(y * dst_w + x1) as usize];
        let (a, b) = ((x0 - ox) as usize, (x1 - ox) as usize);
        if mirror {
            let n = row.len();
            for (o, p) in out.iter_mut().zip(row[n - b..n - a].iter().rev()) {
                *o = *p;
            }
        } else {
            out.copy_from_slice(&row[a..b]);
        }
    }
}

/// Dibuja `src` sobre `dst` (que está vacío) con la transformación `t`
/// (origen → destino), con filtro bilineal en enteros (punto fijo 16.16).
/// Hace lo mismo que `draw_pixmap` de tiny-skia para este caso pero mucho más
/// rápido: en cada fila solo recorre el tramo donde cae el sprite y no mezcla
/// (el fondo ya es transparente).
fn blit_affine(dst: &mut [u32], dst_w: i32, src: &Tex, t: Transform) {
    let Some(inv) = t.invert() else { return };
    let (sw, sh) = (src.w, src.h);
    let (dw, dh) = (dst_w, dst.len() as i32 / dst_w);
    let b = map_rect(&t, RectF::new(0.0, 0.0, sw as f64, sh as f64))
        .to_aligned()
        .adjusted(-1, -1, 1, 1)
        .intersected(&Rect::new(0, 0, dw, dh));
    if b.is_empty() {
        return;
    }
    // Mezcla dos pixeles premultiplicados con peso w (0..=256) para b.
    #[inline(always)]
    fn lerp(a: u32, b: u32, w: u32) -> u32 {
        let iw = 256 - w;
        let rb = (((a & 0x00FF_00FF) * iw + (b & 0x00FF_00FF) * w) >> 8) & 0x00FF_00FF;
        let ga = (((a >> 8) & 0x00FF_00FF) * iw + ((b >> 8) & 0x00FF_00FF) * w) & 0xFF00_FF00;
        rb | ga
    }
    // En bilineal se muestrea centrado (u - 0.5) y caben los vecinos del borde (-1).
    let (off, lo, hiu, hiv) = (0.5, -1.0, sw as f32, sh as f32);
    let tex = &src.px[..];
    let stride = src.stride;
    let (du, dv) = (inv.sx, inv.ky);
    const ONE: f32 = 65536.0;
    let (dui, dvi) = ((du * ONE) as i64, (dv * ONE) as i64);
    for y in b.top()..=b.bottom() {
        let (px, py) = (b.left() as f32 + 0.5, y as f32 + 0.5);
        let u0 = inv.sx * px + inv.kx * py + inv.tx - off;
        let v0 = inv.ky * px + inv.sy * py + inv.ty - off;
        // Tramo de x (relativo a b.left) donde lo <= u < hi y lo <= v < hi.
        let (mut a, mut z) = (0.0f32, (b.right() - b.left()) as f32);
        for (f0, d, hi) in [(u0, du, hiu), (v0, dv, hiv)] {
            if d.abs() < 1e-9 {
                if f0 < lo || f0 >= hi {
                    z = -1.0;
                }
            } else {
                let (t1, t2) = ((lo - f0) / d, (hi - f0) / d);
                a = a.max(t1.min(t2));
                z = z.min(t1.max(t2));
            }
        }
        if z < a {
            continue;
        }
        let xa = (a.ceil() as i32).max(0);
        let xz = ((z.ceil() as i32) - 1).min(b.right() - b.left());
        let mut u = ((u0 + du * xa as f32) * ONE) as i64;
        let mut v = ((v0 + dv * xa as f32) * ONE) as i64;
        if xz < xa {
            continue;
        }
        let row = (y * dw + b.left()) as usize;
        for out in &mut dst[row + xa as usize..=row + xz as usize] {
            // +1: el borde transparente. Por el recorte del tramo, el índice
            // siempre cae dentro; aun así se clampa por si el redondeo se pasa.
            let tx = ((u >> 16) as i32 + 1).clamp(0, sw) as usize;
            let ty = ((v >> 16) as i32 + 1).clamp(0, sh) as usize;
            let i0 = ty * stride + tx;
            let (a, b, c, d) = (tex[i0], tex[i0 + 1], tex[i0 + stride], tex[i0 + stride + 1]);
            // Lo transparente alrededor de Natsuki: nada que mezclar.
            if a | b | c | d != 0 {
                let wx = ((u >> 8) & 0xFF) as u32;
                let wy = ((v >> 8) & 0xFF) as u32;
                *out = lerp(lerp(a, b, wx), lerp(c, d, wx), wy);
            }
            u += dui;
            v += dvi;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sprite() -> (Pixmap, Tex) {
        let p = load_sprite(HAPPY_PNG, 1.0).unwrap();
        let t = Tex::new(&p);
        (p, t)
    }

    /// Mismo dibujo que tiny-skia (±2 de 255 por canal en promedio).
    #[test]
    fn blit_igual_que_tiny_skia() {
        let (src, tex) = sprite();
        for (ang, sx, sy) in [(3.0f32, 1.0f32, 1.0f32), (37.0, 1.0, 1.0), (181.0, -1.0, 1.0), (90.0, 0.8, 1.2)] {
            let t = Transform::from_translate(130.3, 130.6)
                .pre_concat(Transform::from_rotate(ang))
                .pre_scale(sx, sy)
                .pre_translate(-(src.width() as f32) / 2.0, -(src.height() as f32) / 2.0);
            let mut a = Pixmap::new(265, 265).unwrap();
            let mut b = Pixmap::new(265, 265).unwrap();
            let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
            a.draw_pixmap(0, 0, src.as_ref(), &paint, t, None);
            let mut out = vec![0u32; 265 * 265];
            blit_affine(&mut out, 265, &tex, t);
            for (o, p) in b.data_mut().chunks_exact_mut(4).zip(&out) {
                let [bl, g, r, al] = p.to_le_bytes();
                o.copy_from_slice(&[r, g, bl, al]);
            }
            let diff: u64 = a.data().iter().zip(b.data()).map(|(p, q)| (*p as i32 - *q as i32).unsigned_abs() as u64).sum();
            let opaque = a.data().chunks(4).filter(|p| p[3] > 0).count() as u64;
            let avg = diff as f64 / (opaque * 4) as f64;
            assert!(avg < 2.0, "ángulo {ang}: diferencia media {avg}");
        }
    }

    #[test]
    #[ignore]
    fn bench_blit() {
        let (src, tex) = sprite();
        let t = Transform::from_translate(130.0, 130.0)
            .pre_concat(Transform::from_rotate(33.0))
            .pre_translate(-(src.width() as f32) / 2.0, -(src.height() as f32) / 2.0);
        let mut d = Pixmap::new(265, 265).unwrap();
        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
        let n = 2000;
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            d.fill(tiny_skia::Color::TRANSPARENT);
            d.draw_pixmap(0, 0, src.as_ref(), &paint, t, None);
        }
        let a = t0.elapsed() / n;
        let mut out = vec![0u32; 265 * 265];
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            out.fill(0);
            blit_affine(&mut out, 265, &tex, t);
        }
        let b = t0.elapsed() / n;
        eprintln!("por cuadro: tiny-skia {a:?} · blit_affine {b:?}");
    }
}

fn alpha_of(p: u32) -> u8 {
    (p >> 24) as u8
}

fn ease(t: f64) -> f64 {
    1.0 - (1.0 - t) * (1.0 - t)
}

fn map_rect(t: &Transform, r: RectF) -> RectF {
    let mut pts = [
        Point::from_xy(r.x as f32, r.y as f32),
        Point::from_xy((r.x + r.w) as f32, r.y as f32),
        Point::from_xy(r.x as f32, (r.y + r.h) as f32),
        Point::from_xy((r.x + r.w) as f32, (r.y + r.h) as f32),
    ];
    t.map_points(&mut pts);
    let (mut l, mut tp, mut rr, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in pts {
        l = l.min(p.x);
        tp = tp.min(p.y);
        rr = rr.max(p.x);
        b = b.max(p.y);
    }
    RectF::new(l as f64, tp as f64, (rr - l) as f64, (b - tp) as f64)
}

/// Agranda un rectángulo hasta múltiplos de g px: mientras se mueve, la caja
/// cambia muchas menos veces (cada cambio de forma le cuesta trabajo a KWin).
fn snap_out(r: Rect, g: i32) -> Rect {
    let r = r.intersected(&Rect::new(0, 0, 1 << 20, 1 << 20));
    let l = (r.left() / g) * g;
    let t = (r.top() / g) * g;
    let rr = ((r.right() + g) / g) * g;
    let b = ((r.bottom() + g) / g) * g;
    Rect::from_corners(l, t, rr - 1, b - 1)
}

fn rects_eq(a: &[Rectangle], b: &[Rectangle]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(p, q)| p.x == q.x && p.y == q.y && p.width == q.width && p.height == q.height)
}

fn rect_x(r: &Rect) -> Rectangle {
    Rectangle { x: r.x as i16, y: r.y as i16, width: r.w as u16, height: r.h as u16 }
}

impl Pet {
    pub fn new(x: &mut X, screens: &Screens, rng: &mut Rng, scale: f64, fps: i32, calm: f64) -> Res<Pet> {
        let dpr = x.dpr;
        let pout = Tex::new(&load_sprite(POUT_PNG, scale * dpr)?);
        let happy = Tex::new(&load_sprite(HAPPY_PNG, scale * dpr)?);
        let w = pout.w.max(happy.w) as f64;
        let h = pout.h.max(happy.h) as f64;
        let k = h / 160.0;
        let side = (w.hypot(h) * 1.2).ceil() as i32 + 8;
        let frame = vec![0u32; (side * side) as usize];
        let centered = |v: f64| (side / 2) as f64 + if v as i32 % 2 == 1 { 0.5 } else { 0.0 };
        let (cx, cy) = (centered(w), centered(h));
        let fps = fps.clamp(15, 144);

        let win = x.create_window(
            side as u16,
            side as u16,
            EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::BUTTON_MOTION | EventMask::EXPOSURE,
            "Natsuki",
            false,
        )?;
        let gc = x.create_gc(win)?;
        x.set_cursor(win, x.cursor_hand);

        let now = Instant::now();
        let a = screens.primary().avail;
        let mut pet = Pet {
            win,
            gc,
            pout,
            happy,
            sprite: Spr::Happy,
            frame,
            mask: Vec::new(),
            mask_bound: Rect::default(),
            mask_is_box: false,
            prev_box: Rect::default(),
            last_drawn: Rect::default(),
            win_pos: (i32::MIN, i32::MIN),
            region_buf: Vec::new(),
            runs_prev: Vec::new(),
            runs_cur: Vec::new(),
            mask_sets: 0,
            w,
            h,
            side,
            cx,
            cy,
            k,
            dpr,
            calm,
            interval: Duration::from_secs_f64(1.0 / fps as f64),
            frame_next: None,
            clock: now,
            behavior_at: None,
            // Aparece cayendo desde arriba, del lado derecho (como Teto).
            x: a.right() as f64 - rng.f(200.0, 420.0) * k,
            y: a.top() as f64 + h + 10.0,
            vx: 0.0,
            vy: 0.0,
            sx: 1.0,
            sy: 1.0,
            angle: 0.0,
            spin: 0.0,
            facing: -1,
            st: St::Air,
            st_t: 0.0,
            hops_left: 0,
            hop_vx: 0.0,
            hop_vy: 0.0,
            hop_spin: 0.0,
            alternate: false,
            press_pos: PointF::default(),
            press_time: now,
            press_st: St::Ground,
            press_x: 0.0,
            press_y: 0.0,
            drag_moved: false,
            last_press: None,
            grabbing_cursor: false,
            phys: Physics::new(),
            impacts: Vec::new(),
            sq: 0.0,
            sq_v: 0.0,
            sq_phi: 0.0,
            sq_pivot: PointF::default(),
            paused: false,
            panels: Vec::new(),
            dust_out: Vec::new(),
            menu_at: None,
            want_trim: false,
        };
        pet.move_only(x);
        x.conn.map_window(win)?;
        pet.render(x, true);
        pet.frame_on();
        Ok(pet)
    }

    pub fn phys_scale(&self) -> f64 {
        self.k
    }

    fn spr(&self) -> &Tex {
        match self.sprite {
            Spr::Pout => &self.pout,
            Spr::Happy => &self.happy,
        }
    }

    // --- Geometría -----------------------------------------------------------

    fn work_at(scr: &Screens, x: f64, y: f64) -> Rect {
        scr.nearest(x as i32, (y - 4.0) as i32).avail
    }
    fn monitor_at(scr: &Screens, x: f64, y: f64) -> bool {
        scr.at(x as i32, y as i32).is_some()
    }
    fn ground(&self, scr: &Screens) -> f64 {
        self.ground_at(scr, self.x, self.y)
    }

    /// Suelo: borde de abajo de la pantalla, o la parte de ARRIBA del panel si hay
    /// uno abajo (se para sobre la barra de tareas en vez de taparle los iconos).
    fn ground_at(&self, scr: &Screens, x: f64, y: f64) -> f64 {
        let a = Self::work_at(scr, x, y);
        let mut g = (a.bottom() + 1) as f64;
        for p in &self.panels {
            if x < p.left() as f64 || x > p.right() as f64 {
                continue;
            }
            if p.top() > a.top() + a.h / 2 && (p.top() as f64) < g {
                g = p.top() as f64;
            }
        }
        g
    }

    /// Cuerpos fijos para box2d: suelo (o encima del panel), paredes y techo de
    /// cada pantalla, solo donde NO hay otra pantalla pegada (así cruza de monitor).
    fn static_bodies(&self, scr: &Screens) -> Vec<RectF> {
        const T: f64 = 2000.0; // grosor (no se la salta aunque vaya rápido)
        const S: f64 = 8.0; // muestreo
        let mut out = Vec::new();
        // Junta muestras iguales en tramos: f(pos) devuelve NaN = sin cuerpo.
        fn runs(from: f64, to: f64, f: impl Fn(f64) -> f64, mut make: impl FnMut(f64, f64, f64)) {
            let mut start = from;
            let mut cur = f(from + S / 2.0);
            let mut p = from + S;
            loop {
                let end = p >= to;
                let v = if end { f64::NAN } else { f((p + S / 2.0).min(to - 1.0)) };
                let same = !end && ((v.is_nan() && cur.is_nan()) || (v - cur).abs() < 0.5);
                if !same {
                    if !cur.is_nan() {
                        make(start, p.min(to), cur);
                    }
                    start = p;
                    cur = v;
                }
                if end {
                    break;
                }
                p += S;
            }
        }
        for (si, m) in scr.list.iter().enumerate() {
            let (g, a) = (m.geom, m.avail);
            let other = |x: f64, y: f64| scr.at(x as i32, y as i32).is_some_and(|o| o != si);
            let cy = (a.center_y() + 4) as f64;
            // suelo: a la altura de ground_at (respeta el panel de abajo)
            runs(
                a.left() as f64,
                (a.right() + 1) as f64,
                |x| if other(x, (g.bottom() + 2) as f64) { f64::NAN } else { self.ground_at(scr, x, cy) },
                |x0, x1, y| out.push(RectF::new(x0, y, x1 - x0, T)),
            );
            // techo
            runs(
                a.left() as f64,
                (a.right() + 1) as f64,
                |x| if other(x, (g.top() - 2) as f64) { f64::NAN } else { a.top() as f64 },
                |x0, x1, y| out.push(RectF::new(x0, y - T, x1 - x0, T)),
            );
            // paredes (se alargan para tapar las esquinas)
            let ext = |y0: f64, y1: f64| {
                let up = if y0 <= a.top() as f64 { T } else { 0.0 };
                let down = if y1 >= a.bottom() as f64 { T } else { 0.0 };
                (y0 - up, (y1 - y0) + up + down)
            };
            runs(
                a.top() as f64,
                (a.bottom() + 1) as f64,
                |y| if other((g.left() - 2) as f64, y) { f64::NAN } else { a.left() as f64 },
                |y0, y1, x| {
                    let (yy, hh) = ext(y0, y1);
                    out.push(RectF::new(x - T, yy, T, hh));
                },
            );
            runs(
                a.top() as f64,
                (a.bottom() + 1) as f64,
                |y| if other((g.right() + 2) as f64, y) { f64::NAN } else { (a.right() + 1) as f64 },
                |y0, y1, x| {
                    let (yy, hh) = ext(y0, y1);
                    out.push(RectF::new(x, yy, T, hh));
                },
            );
        }
        out
    }

    fn flip(&self) -> f64 {
        if (self.facing > 0) == SPRITE_FACES_LEFT {
            -1.0
        } else {
            1.0
        }
    }

    fn sprite_transform(&self) -> Transform {
        let mut t = Transform::from_translate(self.cx as f32, self.cy as f32);
        if self.sq != 0.0 {
            // Aplastado de caricatura: se comprime en la dirección del golpe y se
            // ensancha de lado, con el punto de contacto fijo (pegadita a la pared).
            let phi = self.sq_phi.to_degrees() as f32;
            let (px, py) = (self.sq_pivot.x as f32, self.sq_pivot.y as f32);
            t = t
                .pre_translate(px, py)
                .pre_concat(Transform::from_rotate(phi))
                .pre_scale((1.0 - self.sq) as f32, (1.0 + self.sq * 0.7) as f32)
                .pre_concat(Transform::from_rotate(-phi))
                .pre_translate(-px, -py);
        }
        t.pre_concat(Transform::from_rotate(self.angle as f32))
            .pre_translate(0.0, (self.h / 2.0) as f32)
            .pre_scale((self.sx * self.flip()) as f32, self.sy as f32)
    }

    fn opaque_at(&self, lx: i32, ly: i32) -> bool {
        let inside = lx >= 0 && ly >= 0 && lx < self.side && ly < self.side;
        inside && alpha_of(self.frame[(ly * self.side + lx) as usize]) > ALPHA_MIN
    }

    // --- Dibujo ----------------------------------------------------------------

    /// Recorte EXACTO a los píxeles visibles de Natsuki: los clics en lo
    /// transparente pasan a la ventana de atrás. Las filas iguales seguidas se
    /// juntan en una sola franja (muchos menos rectángulos que mandarle a X).
    fn visible_region(&mut self, b: Rect) {
        self.region_buf.clear();
        self.runs_prev.clear();
        let mut band_start = 0usize; // índice en region_buf donde empieza la franja actual
        let w = self.side;
        let data = &self.frame[..];
        for ly in b.top()..=b.bottom() {
            self.runs_cur.clear();
            let row = ly as usize * w as usize;
            let mut start = -1;
            for lx in b.left()..=b.right() + 1 {
                let on = lx <= b.right() && alpha_of(data[row + lx as usize]) > ALPHA_MIN;
                if on && start < 0 {
                    start = lx;
                } else if !on && start >= 0 {
                    self.runs_cur.push((start, lx - start));
                    start = -1;
                }
            }
            if !self.runs_cur.is_empty() && self.runs_cur == self.runs_prev {
                for r in &mut self.region_buf[band_start..] {
                    r.height += 1;
                }
            } else {
                band_start = self.region_buf.len();
                for &(x0, len) in &self.runs_cur {
                    self.region_buf.push(Rectangle { x: x0 as i16, y: ly as i16, width: len as u16, height: 1 });
                }
                std::mem::swap(&mut self.runs_prev, &mut self.runs_cur);
                continue;
            }
        }
    }

    fn move_only(&mut self, x: &X) {
        let nx = (self.x - self.cx).round() as i32;
        let ny = (self.y - (self.cy + self.h / 2.0)).round() as i32;
        if (nx, ny) != self.win_pos {
            self.win_pos = (nx, ny);
            x.move_window(self.win, nx, ny);
        }
    }

    /// Dibuja el cuadro, dice dónde recibe clics y mueve la ventana. exact = clics
    /// exactos en los píxeles visibles (quieta); si no, una sola caja (en movimiento).
    fn render(&mut self, x: &mut X, exact: bool) {
        let t = self.sprite_transform();
        // Borrar solo donde estaba el cuadro anterior.
        let old = self.last_drawn;
        for row in self.frame.chunks_exact_mut(self.side as usize).skip(old.y as usize).take(old.h as usize) {
            row[old.x as usize..(old.x + old.w) as usize].fill(0);
        }
        {
            let plain = (self.sx - 1.0).abs() < 1e-3 && (self.sy - 1.0).abs() < 1e-3 && self.angle.abs() < 1e-3 && self.sq == 0.0;
            let mirror = self.flip() < 0.0;
            let tex = match self.sprite {
                Spr::Pout => &self.pout,
                Spr::Happy => &self.happy,
            };
            if plain {
                // Derecha y sin deformar: copia exacta, con los pies en su renglón.
                let ox = (self.cx - tex.w as f64 / 2.0).floor() as i32;
                let oy = (self.cy + self.h / 2.0) as i32 - tex.h;
                blit_copy(&mut self.frame, self.side, tex, ox, oy, mirror);
            } else {
                let tt = t.pre_translate(-tex.w as f32 / 2.0, -tex.h as f32);
                blit_affine(&mut self.frame, self.side, tex, tt);
            }
        }
        let full = Rect::new(0, 0, self.side, self.side);
        let bx = map_rect(&t, RectF::new(-self.w / 2.0, -self.h, self.w, self.h))
            .to_aligned()
            .adjusted(-1, -1, 1, 1)
            .intersected(&full);
        // La 2.8 mandaba un recorte exacto (cientos de rectángulos) en CADA cuadro.
        //  • quieta → recorte exacto (lo transparente deja pasar el clic);
        //  • moviéndose → UNA caja que la envuelve, en pasos de 16 px.
        // Y en ambos casos solo se manda si de verdad cambió.
        let mut changed = false;
        if exact {
            self.visible_region(bx);
            if self.region_buf.is_empty() && !bx.is_empty() {
                self.region_buf.push(rect_x(&bx));
            }
            if !rects_eq(&self.region_buf, &self.mask) || self.mask_is_box {
                std::mem::swap(&mut self.mask, &mut self.region_buf);
                self.mask_bound = bx;
                changed = true;
            }
            self.mask_is_box = false;
        } else {
            // La caja envuelve el cuadro nuevo Y el anterior (sin compositor también
            // recorta lo visible, y así nunca se le corta un pedazo).
            let need = bx.united(&self.prev_box);
            let cur = self.mask_bound;
            let keep = self.mask_is_box && cur.contains_rect(&need) && cur.area() <= 1.6 * need.area();
            if !keep {
                let r = snap_out(need.adjusted(-6, -6, 6, 6), 16).intersected(&full);
                if !(self.mask_is_box && r == cur) {
                    self.mask.clear();
                    self.mask.push(rect_x(&r));
                    self.mask_bound = r;
                    changed = true;
                }
                self.mask_is_box = true;
            }
        }
        self.prev_box = bx;
        // Subir solo lo que cambió (lo nuevo + lo que hay que borrar del anterior).
        let dirty = bx.united(&self.last_drawn);
        self.last_drawn = bx;
        // La forma va ANTES que el dibujo: Xwayland la aplica junto con ese cuadro, y
        // sin compositor el servidor borra la ventana cuando el recorte crece.
        if changed {
            x.set_hit_shape(self.win, &self.mask);
            self.mask_sets += 1;
        }
        x.put(self.win, self.gc, &self.frame, self.side, dirty);
        self.move_only(x);
        // Si el recorte exacto creció mucho (p. ej. tras un giro), no guardar la capacidad.
        if self.region_buf.capacity() > 4096 {
            self.region_buf = Vec::new();
        }
    }

    /// Un pedazo de la ventana se volvió a ver (Expose): repintar solo ese pedazo.
    pub fn expose(&mut self, x: &mut X, r: Rect) {
        x.put(self.win, self.gc, &self.frame, self.side, r.intersected(&self.last_drawn));
    }

    // --- Bucle de animación (solo corre mientras se mueve) ---------------------

    fn frame_on(&mut self) {
        if self.frame_next.is_some() {
            return;
        }
        let now = Instant::now();
        self.clock = now;
        self.frame_next = Some(now + self.interval);
    }

    fn frame_off(&mut self) {
        self.frame_next = None;
    }

    /// Se está moviendo (hay cuadros programados).
    pub fn animating(&self) -> bool {
        self.frame_next.is_some()
    }

    pub fn frame_interval(&self) -> Duration {
        self.interval
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        match (self.frame_next, self.behavior_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Devuelve true si dibujó un cuadro (el polvo aprovecha ese mismo despertar).
    pub fn tick(&mut self, now: Instant, x: &mut X, scr: &Screens, rng: &mut Rng) -> bool {
        if self.behavior_at.is_some_and(|t| t <= now) {
            self.behavior_at = None;
            self.do_behavior(scr, rng);
        }
        if let Some(t) = self.frame_next {
            if t <= now {
                // El cuadro se dibuja para la hora que le TOCABA, no para la hora en que
                // alcanzó a despertar: con la compu cargada despierta tarde unos ms al
                // azar, y si eso entra en la posición se ve como tirones. Si se perdió
                // cuadros enteros se los salta, sin salirse de la misma rejilla.
                let lost = (now - t).as_nanos() / self.interval.as_nanos();
                let due = t + self.interval * lost as u32;
                self.frame_next = Some(due + self.interval);
                if x.behind() {
                    return false; // el siguiente cuadro avanza lo de los dos
                }
                self.on_frame(due, x, scr, rng);
                return true;
            }
        }
        false
    }

    fn on_frame(&mut self, now: Instant, x: &mut X, scr: &Screens, rng: &mut Rng) {
        let dt = now.duration_since(self.clock).as_secs_f64().min(0.1);
        self.clock = now;
        if dt <= 0.0 {
            return;
        }
        self.step_squash(dt);
        if self.st == St::Phys {
            self.step_physics(dt, scr);
        } else {
            // sub-pasos para que la física sea igual a cualquier fps
            let n = (dt / 0.008).ceil() as i32;
            for _ in 0..n {
                self.step(dt / n as f64, scr, rng);
            }
        }
        // Último cuadro (se queda quieta): recorte exacto. Si no, la caja.
        let done = self.st == St::Ground && !self.squashing();
        self.render(x, done);
        if done {
            self.frame_off();
            self.want_trim = true;
            self.schedule_behavior(rng);
        }
    }

    fn step(&mut self, dt: f64, scr: &Screens, rng: &mut Rng) {
        let wa = Self::work_at(scr, self.x, self.y);
        let half = self.w / 2.0;
        let gnd = self.ground(scr);
        let grav = 2600.0 * self.k;
        let (left, right) = (wa.left() as f64, (wa.right() + 1) as f64);
        self.st_t += dt;

        match self.st {
            St::Phys => {}
            St::Crouch => {
                let t = (self.st_t / 0.11).min(1.0);
                self.sy = 1.0 - 0.2 * ease(t);
                self.sx = 1.0 + 0.12 * ease(t);
                self.y = gnd;
                if t >= 1.0 {
                    self.vx = self.hop_vx;
                    self.vy = self.hop_vy;
                    let flight = 2.0 * -self.vy / grav;
                    self.spin = if flight > 0.0 { self.hop_spin / flight } else { 0.0 };
                    self.sprite = Spr::Happy;
                    self.st = St::Air;
                    self.st_t = 0.0;
                }
            }
            St::Air => {
                self.vy += grav * dt;
                self.x += self.vx * dt;
                self.y += self.vy * dt;
                self.angle += self.spin * dt;
                let st = 1.0 + (self.vy.abs() / (7000.0 * self.k)).min(0.14);
                self.sy = st;
                self.sx = 1.0 / st;
                // paredes (si no hay otro monitor al lado)
                if self.x - half < left && !Self::monitor_at(scr, self.x - half - 2.0, self.y - 10.0) {
                    self.impact(PointF::new(-1.0, 0.0), PointF::new(-half, 0.0), self.vx.abs(), true);
                    self.x = left + half;
                    self.vx = self.vx.abs() * 0.5;
                    self.hop_vx = self.hop_vx.abs();
                    self.facing = 1;
                }
                if self.x + half > right && !Self::monitor_at(scr, self.x + half + 2.0, self.y - 10.0) {
                    self.impact(PointF::new(1.0, 0.0), PointF::new(half, 0.0), self.vx.abs(), true);
                    self.x = right - half;
                    self.vx = -self.vx.abs() * 0.5;
                    self.hop_vx = -self.hop_vx.abs();
                    self.facing = -1;
                }
                if self.y - self.h < wa.top() as f64 && self.vy < 0.0 {
                    self.impact(PointF::new(0.0, -1.0), PointF::new(0.0, -self.h / 2.0), self.vy.abs(), true);
                    self.vy = self.vy.abs() * 0.3;
                }
                let g2 = self.ground(scr);
                if self.y >= g2 && self.vy > 0.0 {
                    self.y = g2;
                    self.angle = 0.0;
                    self.spin = 0.0;
                    self.st = St::Land;
                    self.st_t = 0.0;
                    self.vx = 0.0;
                }
            }
            St::Land => {
                let t = (self.st_t / 0.16).min(1.0);
                let sq = 0.22 * (1.0 - ease(t));
                self.sy = 1.0 - sq;
                self.sx = 1.0 + sq * 0.6;
                self.y = gnd;
                if t >= 1.0 {
                    self.sx = 1.0;
                    self.sy = 1.0;
                    self.hops_left -= 1;
                    if self.hops_left > 0 {
                        self.st = St::Crouch;
                        self.st_t = 0.0;
                        if self.alternate {
                            // bailar: cada vuelta al revés
                            self.hop_spin = -self.hop_spin;
                            self.facing = -self.facing;
                        }
                        if self.hop_vx != 0.0 {
                            // no te salgas de la pantalla caminando
                            if self.x - half < left + 40.0 * self.k {
                                self.hop_vx = self.hop_vx.abs();
                            }
                            if self.x + half > right - 40.0 * self.k {
                                self.hop_vx = -self.hop_vx.abs();
                            }
                            self.facing = if self.hop_vx > 0.0 { 1 } else { -1 };
                        }
                    } else {
                        self.hops_left = 0;
                        self.alternate = false;
                        self.st = St::Ground;
                        self.st_t = 0.0;
                        self.rest_sprite(rng);
                    }
                }
            }
            St::Ground => {
                self.sx = 1.0;
                self.sy = 1.0;
                self.angle = 0.0;
                if (self.y - gnd).abs() > 1.0 {
                    // cambió la barra de tareas o el monitor
                    self.st = St::Air;
                    self.vy = 0.0;
                }
            }
        }
    }

    // --- Comportamiento (el de Teto) ---------------------------------------------

    fn rest_sprite(&mut self, rng: &mut Rng) {
        self.sprite = if rng.i(0, 3) == 0 { Spr::Happy } else { Spr::Pout };
    }

    fn schedule_behavior(&mut self, rng: &mut Rng) {
        self.behavior_at = None;
        if !self.paused {
            self.behavior_at = Some(Instant::now() + Duration::from_secs_f64(rng.f(3.0, 9.0) * self.calm));
        }
    }

    fn start_hops(&mut self, n: i32, vx: f64, vy: f64, spin_deg: f64, alternate: bool) {
        if self.st == St::Phys {
            return;
        }
        // En el aire: el aterrizaje actual gasta uno, así la acción sigue al caer.
        self.hops_left = if self.st == St::Air { n + 1 } else { n };
        self.hop_vx = vx;
        self.hop_vy = vy;
        self.hop_spin = spin_deg;
        self.alternate = alternate;
        if vx > 0.0 {
            self.facing = 1;
        }
        if vx < 0.0 {
            self.facing = -1;
        }
        if self.st == St::Ground || self.st == St::Land {
            self.st = St::Crouch;
            self.st_t = 0.0;
        }
        self.behavior_at = None;
        self.frame_on();
    }

    fn dir_away_from_walls(&self, scr: &Screens, dir: i32) -> i32 {
        let wa = Self::work_at(scr, self.x, self.y);
        let margin = 220.0 * self.k;
        if self.x - (wa.left() as f64) < margin {
            return 1;
        }
        if (wa.right() + 1) as f64 - self.x < margin {
            return -1;
        }
        dir
    }

    fn do_behavior(&mut self, scr: &Screens, rng: &mut Rng) {
        if self.paused || self.st != St::Ground {
            return;
        }
        let r = rng.f(0.0, 1.0);
        let d0 = if rng.f(0.0, 1.0) < 0.5 { -1 } else { 1 };
        let dir = self.dir_away_from_walls(scr, d0) as f64;
        let k = self.k;
        if r < 0.5 {
            let n = rng.i(2, 5);
            self.start_hops(n, dir * 230.0 * k, -520.0 * k, 0.0, false); // caminar a saltitos
        } else if r < 0.7 {
            let n = rng.i(2, 3);
            self.start_hops(n, 0.0, -430.0 * k, 0.0, false); // rebotar en su lugar
        } else if r < 0.85 {
            self.start_hops(1, dir * 160.0 * k, -980.0 * k, 0.0, false); // brinco grande
        } else {
            self.start_hops(1, dir * 60.0 * k, -900.0 * k, dir * 360.0, false); // pirueta
        }
    }

    pub fn jump(&mut self, scr: &Screens) {
        let d = self.dir_away_from_walls(scr, self.facing) as f64;
        self.start_hops(1, d * 120.0 * self.k, -1000.0 * self.k, 0.0, false);
    }
    pub fn pirouette(&mut self, scr: &Screens) {
        let d = self.dir_away_from_walls(scr, self.facing) as f64;
        self.start_hops(1, 0.0, -950.0 * self.k, d * 360.0, false);
    }
    fn bounce(&mut self) {
        self.start_hops(1, 0.0, -380.0 * self.k, 0.0, false);
    }
    pub fn dance(&mut self, scr: &Screens) {
        let d = self.dir_away_from_walls(scr, self.facing) as f64;
        self.start_hops(4, 0.0, -820.0 * self.k, d * 360.0, true);
    }

    pub fn set_paused(&mut self, p: bool) {
        self.paused = p;
        if p {
            self.behavior_at = None;
            if self.st != St::Ground {
                // termina este salto y ya
                self.hops_left = self.hops_left.min(1);
                self.alternate = false;
            }
        } else if self.st == St::Ground {
            self.behavior_at = Some(Instant::now() + Duration::from_millis(800));
        }
    }

    /// Barras de tareas (rectángulos en px de X): se para encima.
    pub fn set_panels(&mut self, panels: Vec<Rect>, x: &mut X, scr: &Screens) {
        self.panels = panels;
        if self.st != St::Ground {
            return;
        }
        let g = self.ground(scr);
        if g < self.y - 1.0 {
            // el panel quedó encima de sus pies: súbela
            self.y = g;
            self.render(x, true);
        } else if g > self.y + 1.0 {
            self.st = St::Air;
            self.vy = 0.0;
            self.frame_on();
        }
    }

    pub fn screens_changed(&mut self, scr: &Screens) {
        if self.st != St::Ground {
            return;
        }
        let wa = Self::work_at(scr, self.x, self.y);
        let m = 80.0 * self.dpr;
        self.x = self.x.clamp(wa.left() as f64 + m, (wa.right() as f64 - m).max(wa.left() as f64 + m));
        self.st = St::Air;
        self.vy = 0.0;
        self.frame_on();
    }

    // --- Ratón ---------------------------------------------------------------------

    pub fn button_press(&mut self, x: &mut X, scr: &Screens, rng: &mut Rng, button: u8, local: (i16, i16), root: (i16, i16), time: u32) {
        // Solo cuenta si le picas a Natsuki, no al hueco transparente de la ventana.
        if !self.opaque_at(local.0 as i32, local.1 as i32) {
            return;
        }
        if button == 3 {
            self.menu_at = Some((root.0 as i32, root.1 as i32));
            return;
        }
        if button != 1 {
            return;
        }
        // Doble clic (como Qt: el segundo clic llega como «doble clic», no como clic).
        if let Some((t0, x0, y0)) = self.last_press {
            let tol = (4.0 * self.dpr) as i16;
            if time.wrapping_sub(t0) < DOUBLE_CLICK_MS && (root.0 - x0).abs() <= tol && (root.1 - y0).abs() <= tol {
                self.last_press = None;
                self.double_click(x, scr, rng, root);
                return;
            }
        }
        self.last_press = Some((time, root.0, root.1));
        self.grab_at(x, scr, rng, PointF::new(root.0 as f64, root.1 as f64));
    }

    /// La agarras de donde le picaste (patita, coleta, cabeza…) SIN reiniciar nada:
    /// si iba volando, cayendo o brincando, se pasa al motor de física con la misma
    /// pose, posición y velocidad, y tu cursor se vuelve el pivote de un pin.
    fn grab_at(&mut self, x: &mut X, scr: &Screens, rng: &mut Rng, cursor: PointF) {
        self.press_st = self.st;
        self.press_x = self.x;
        self.press_y = self.y;
        self.press_pos = cursor;
        self.press_time = Instant::now();
        self.drag_moved = false;
        self.behavior_at = None;
        if self.st != St::Phys {
            let (mut vx, mut vy, mut spin) = (0.0, 0.0, 0.0);
            if self.st == St::Air {
                // sigue su vuelo
                vx = self.vx;
                vy = self.vy;
                spin = self.spin;
            }
            self.sx = 1.0;
            self.sy = 1.0;
            self.start_physics(scr, vx, vy, spin);
        }
        let s = if rng.i(0, 1) == 1 { 1.0 } else { -1.0 };
        self.phys.grab(cursor, s);
        self.sprite = Spr::Pout;
        if !self.grabbing_cursor {
            self.grabbing_cursor = true;
            x.set_cursor(self.win, x.cursor_grab);
        }
        self.frame_on();
    }

    pub fn motion(&mut self, root: (i16, i16)) {
        if !self.phys.held() {
            return;
        }
        let c = PointF::new(root.0 as f64, root.1 as f64);
        if (c - self.press_pos).manhattan() > 4.0 * self.dpr {
            self.drag_moved = true;
        }
        self.phys.set_target(c);
    }

    pub fn button_release(&mut self, x: &mut X, scr: &Screens, button: u8) {
        if button != 1 || !self.phys.held() {
            return;
        }
        if self.grabbing_cursor {
            self.grabbing_cursor = false;
            x.set_cursor(self.win, x.cursor_hand);
        }
        let click = !self.drag_moved && self.press_time.elapsed() < Duration::from_millis(300);
        if click && (self.press_st == St::Ground || self.press_st == St::Land) {
            // Clic simple estando parada: saltito, como antes (sin física).
            self.phys.stop();
            self.x = self.press_x;
            self.y = self.ground(scr);
            self.angle = 0.0;
            self.st = St::Ground;
            self.sprite = Spr::Happy;
            self.bounce();
            self.render(x, false);
            return;
        }
        // Soltarla: se quita el pin y sigue con la velocidad que traía (lanzamiento).
        self.phys.release(3200.0 * self.k);
        self.sprite = Spr::Happy;
        self.frame_on();
    }

    fn double_click(&mut self, x: &mut X, scr: &Screens, rng: &mut Rng, root: (i16, i16)) {
        if self.st == St::Phys {
            // atraparla otra vez en el aire
            self.grab_at(x, scr, rng, PointF::new(root.0 as f64, root.1 as f64));
        } else {
            self.pirouette(scr);
        }
    }

    // --- Lanzada: física de box2d-lite ------------------------------------------------

    fn start_physics(&mut self, scr: &Screens, vx: f64, vy: f64, spin_deg: f64) {
        // Que no empiece metida en el suelo o fuera del escritorio (box2d la escupiría).
        let wa = Self::work_at(scr, self.x, self.y - self.h / 2.0);
        let (lo, hi) = (wa.left() as f64 + self.w / 2.0, wa.right() as f64 - self.w / 2.0);
        self.x = self.x.clamp(lo, hi.max(lo));
        let (lo, hi) = (wa.top() as f64 + self.h, self.ground(scr));
        self.y = self.y.clamp(lo.min(hi), hi);
        self.st = St::Phys;
        self.hops_left = 0;
        self.alternate = false;
        self.sx = 1.0;
        self.sy = 1.0;
        self.sprite = Spr::Happy;
        let statics = self.static_bodies(scr);
        let shapes = self.collision_shapes();
        self.phys.start(
            &statics,
            &shapes,
            PointF::new(self.x, self.y - self.h / 2.0),
            self.w * 0.8,
            self.h,
            PointF::new(vx, vy),
            self.angle,
            spin_deg,
            100.0 * self.k,
            2600.0 * self.k,
        );
        self.frame_on();
    }

    fn step_physics(&mut self, dt: f64, scr: &Screens) {
        self.phys.step(dt);
        let c = self.phys.center();
        self.angle = self.phys.angle_deg();
        self.x = c.x;
        self.y = c.y + self.h / 2.0;
        let mut hits = std::mem::take(&mut self.impacts);
        self.phys.take_impacts(&mut hits);
        for hit in &hits {
            self.impact(hit.normal, hit.point - c, hit.strength, true);
        }
        hits.clear();
        self.impacts = hits;
        if self.phys.held() {
            return; // mientras la tienes agarrada, no se acaba
        }
        if self.phys.rest_time() > 0.3 || self.phys.age() > 12.0 || !Self::monitor_at(scr, c.x, c.y) {
            self.finish_physics(scr);
        }
    }

    // --- Golpes de caricatura ---------------------------------------------------------

    fn impact(&mut self, normal: PointF, pivot: PointF, strength: f64, dust: bool) {
        let s = strength / self.k; // px/s a escala 1
        if s < 140.0 {
            return;
        }
        let amount = (s / 2000.0 * 0.36).clamp(0.07, 0.36);
        if amount >= self.sq {
            // el golpe más fuerte manda
            self.sq = amount;
            self.sq_v = 0.0;
            self.sq_phi = normal.y.atan2(normal.x);
            self.sq_pivot = pivot;
        }
        if s > 450.0 {
            self.sprite = Spr::Pout; // ¡auch!
        }
        if dust && s > 200.0 {
            let center = PointF::new(self.x, self.y - self.h / 2.0);
            let nl = normal.len();
            let n = if nl > 0.0 { normal / nl } else { PointF::new(0.0, 1.0) };
            // despegadito de la pared
            self.dust_out.push(DustReq { at: center + pivot - n * (10.0 * self.k), normal, strength });
        }
        self.frame_on();
    }

    fn squashing(&self) -> bool {
        self.sq != 0.0 || self.sq_v != 0.0
    }

    /// Resorte con rebotito: se aplasta, se estira de más y vuelve (jiggle).
    fn step_squash(&mut self, dt: f64) {
        if !self.squashing() {
            return;
        }
        let (k, c) = (520.0, 13.0);
        let n = (dt / 0.004).ceil() as i32;
        for _ in 0..n {
            self.sq_v += (-self.sq * k - self.sq_v * c) * (dt / n as f64);
            self.sq += self.sq_v * (dt / n as f64);
        }
        if self.sq.abs() < 0.003 && self.sq_v.abs() < 0.08 {
            self.sq = 0.0;
            self.sq_v = 0.0;
        }
    }

    /// Silueta en 6 franjas horizontales: cada franja es una caja tan ancha como
    /// lo que hay pintado en ella (cabeza con coletas, torso, falda, piernas…).
    fn collision_shapes(&self) -> Vec<RectF> {
        const BANDS: i32 = 6;
        let img = self.spr();
        let (w, h) = (img.w, img.h);
        let (sw, sh) = (w as f64, h as f64);
        let flip = self.flip();
        let alpha = |x: i32, y: i32| alpha_of(img.row(y)[x as usize]);
        let mut out = Vec::with_capacity(BANDS as usize);
        for b in 0..BANDS {
            let (y0, y1) = (h * b / BANDS, h * (b + 1) / BANDS);
            let (mut minx, mut maxx) = (w, -1);
            for y in y0..y1 {
                if let Some(x) = (0..w).find(|&x| alpha(x, y) > ALPHA_MIN) {
                    minx = minx.min(x);
                }
                if let Some(x) = (0..w).rev().find(|&x| alpha(x, y) > ALPHA_MIN) {
                    maxx = maxx.max(x);
                }
            }
            if maxx < minx {
                continue;
            }
            // a coordenadas relativas al centro (los pies están m_h/2 abajo del centro)
            let (mut l, mut r) = (minx as f64 - sw / 2.0, (maxx + 1) as f64 - sw / 2.0);
            if flip < 0.0 {
                (l, r) = (-r, -l);
            }
            let top = y0 as f64 - sh + self.h / 2.0;
            let bot = y1 as f64 - sh + self.h / 2.0;
            out.push(RectF::from_points(PointF::new(l + 1.5, top), PointF::new(r - 1.5, bot)));
        }
        out
    }

    /// Ya se quedó quieta: si cayó parada, aterriza; si quedó acostada o de
    /// cabeza, se levanta de un brinco girando hasta quedar derechita.
    fn finish_physics(&mut self, scr: &Screens) {
        self.phys.stop();
        let a = libm_remainder(self.angle, 360.0);
        let wa = Self::work_at(scr, self.x, self.y - self.h / 2.0);
        let (lo, hi) = (wa.left() as f64 + self.w / 2.0, wa.right() as f64 - self.w / 2.0);
        self.x = self.x.clamp(lo, hi.max(lo));
        let g = self.ground(scr);
        self.hops_left = 0;
        self.vx = 0.0;
        self.spin = 0.0;
        if a.abs() < 12.0 {
            self.angle = 0.0;
            self.y = g;
            self.vy = 0.0;
            self.st = St::Land;
            self.st_t = 0.08; // aterrizaje suavecito
        } else {
            self.angle = a;
            let grav = 2600.0 * self.k;
            let d = self.y - g; // > 0: los «pies» quedaron abajo (está acostada)
            let v0 = (620.0 * self.k).max((2.0 * grav * d).max(0.0).sqrt() * 1.3);
            let t = (v0 + (v0 * v0 - 2.0 * grav * d).max(0.0).sqrt()) / grav; // hasta tocar el suelo
            self.vy = -v0;
            self.spin = -a / t;
            self.st = St::Air;
            self.st_t = 0.0;
            self.sprite = Spr::Pout;
        }
        self.want_trim = true;
        self.frame_on();
    }
}

/// std::remainder de C: x - n·y con n = x/y redondeado al par más cercano.
fn libm_remainder(x: f64, y: f64) -> f64 {
    let n = (x / y).round_ties_even();
    x - n * y
}

/// Pruebas que necesitan un servidor X (p. ej. Xvfb):
///   DISPLAY=:99 cargo test --release -- --ignored --test-threads=1 con_x
#[cfg(test)]
mod con_x {
    use super::*;
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::ImageFormat;
    use x11rb::wrapper::ConnectionExt as _;

    fn quieta(scale: f64, composited: bool) -> (X, Pet) {
        let mut x = X::connect().unwrap();
        x.set_composited(composited);
        let scr = x.read_screens();
        let mut p = Pet::new(&mut x, &scr, &mut Rng::seeded(), scale, 60, 1.0).unwrap();
        (p.x, p.y, p.st, p.sprite) = (900.0, 700.0, St::Ground, Spr::Happy);
        p.render(&mut x, true);
        x.conn.sync().unwrap();
        while x.conn.poll_for_event().unwrap().is_some() {}
        (x, p)
    }

    /// Pixeles visibles del cuadro que no están (iguales) en la ventana.
    fn faltan(x: &X, p: &Pet) -> usize {
        x.conn.sync().unwrap();
        let s = p.side as u16;
        let im = x.conn.get_image(ImageFormat::Z_PIXMAP, p.win, 0, 0, s, s, !0).unwrap().reply().unwrap();
        let win = im.data.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]));
        win.zip(&p.frame).filter(|(a, b)| alpha_of(**b) > ALPHA_MIN && a != *b).count()
    }

    /// Ningún cuadro puede salir cortado o vacío, ni con compositor (forma de
    /// entrada) ni sin él (recorte visible), y SIN esperar a que X mande Expose.
    #[test]
    #[ignore]
    fn ningun_cuadro_parpadea() {
        for composited in [false, true] {
            let (mut x, mut p) = quieta(1.0, composited);
            for i in 0..80 {
                let exact = i % 10 == 9;
                p.angle = if exact { 0.0 } else { (i * 37 % 360) as f64 };
                (p.sx, p.sy) = if exact { (1.0, 1.0) } else { (1.12, 0.8 + (i % 4) as f64 * 0.1) };
                p.x += 3.0;
                p.render(&mut x, exact);
                assert_eq!(faltan(&x, &p), 0, "compositor {composited}, cuadro {i}");
            }
        }
    }

    /// Quieta se ve idéntica al sprite, mire a donde mire y a cualquier escala, con
    /// los pies justo en el suelo.
    #[test]
    #[ignore]
    fn quieta_es_exacta() {
        for scale in [0.5, 0.7, 0.8, 1.0, 1.1, 1.25, 1.3, 1.5, 2.0] {
            let (mut x, mut p) = quieta(scale, true);
            for (spr, facing) in [(Spr::Happy, -1), (Spr::Happy, 1), (Spr::Pout, -1), (Spr::Pout, 1)] {
                (p.sprite, p.facing) = (spr, facing);
                p.render(&mut x, true);
                let s = p.side as usize;
                let rows: Vec<&[u32]> = p.frame.chunks(s).collect();
                let feet = (0..s).rev().find(|&y| rows[y].iter().any(|&c| c != 0)).unwrap();
                assert_eq!(p.win_pos.1 + feet as i32 + 1, 700, "pies, escala {scale}");
                let ox = (p.cx - p.spr().w as f64 / 2.0).floor() as usize;
                let (w, h) = (p.spr().w as usize, p.spr().h);
                let total = p.frame.iter().filter(|&&c| c != 0).count();
                let mut seen = 0;
                for y in 0..h {
                    let mut want = p.spr().row(y).to_vec();
                    if p.flip() < 0.0 {
                        want.reverse();
                    }
                    assert_eq!(&rows[feet + 1 - h as usize + y as usize][ox..ox + w], &want[..], "escala {scale}, fila {y}");
                    seen += want.iter().filter(|&&c| c != 0).count();
                }
                assert_eq!(seen, total, "pixeles de sobra, escala {scale}");
            }
        }
    }
}

//! Polvo de caricatura en el punto del golpe: nubes gorditas con sombra de dos
//! tonos que se funden en un solo contorno y se deshacen en bolitas, más
//! rayitas de impacto y estrellitas en los golpes fuertes.
//!
//! Cada golpe usa SU ventana (transparente, sin ratón, del tamaño justo), así que
//! nunca se recorta a otro. Son unas cuantas, se crean al arrancar DESPUÉS de
//! Natsuki (por eso quedan delante de ella) y se reutilizan toda la sesión:
//! vacías y estacionadas fuera de la pantalla cuando no hay polvo.
//! Se dibujan círculos por tramos directo en una sola imagen que comparten y que
//! solo ocupa memoria mientras hay polvo volando.

use crate::geom::{PointF, Rect, Rng};
use crate::x11::{Res, X};
use std::time::{Duration, Instant};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::xproto::{EventMask, Gcontext, Window};

const MAX_ALIVE: usize = 6; // golpes a la vez (una ventana cada uno)
const PARK: (i32, i32) = (-20000, -20000); // fuera de toda pantalla
const REACH: f64 = 150.0; // hasta dónde llega un golpe (px a escala 1)

// Colores (B, G, R).
const FILL: [f32; 3] = [246.0, 251.0, 255.0]; // crema
const SHADE: [f32; 3] = [230.0, 208.0, 240.0]; // sombra rosa-lila
const LINE: [f32; 3] = [150.0, 112.0, 158.0]; // contorno malva
const PINK: [f32; 3] = [196.0, 146.0, 255.0];
const YELLOW: [f32; 3] = [122.0, 222.0, 255.0];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Puff,
    Streak,
    Star,
}

#[derive(Clone, Copy)]
struct Bit {
    kind: Kind,
    p: PointF, // relativo al centro del golpe
    v: PointF,
    r: f64,     // radio final (o largo de la rayita)
    life: f64,  // segundos
    delay: f64,
    rot: f64,   // giro de la estrella
    lobes: [(f32, f32, f32); 4], // bolitas de la nube (x, y, radio), en radios
}

struct Burst {
    t: f64, // edad (s)
    bits: Vec<Bit>,
}

struct Slot {
    win: Window,
    center: PointF, // centro del golpe en la pantalla
    burst: Option<Burst>,
    last_drawn: Rect,
}

pub struct Dust {
    slots: Vec<Slot>,
    gc: Gcontext,
    k: f32,
    /// size × size, compartida: siempre queda en blanco entre un dibujo y otro.
    frame: Vec<u32>,
    interval: Duration,
    size: i32,
    next: Option<Instant>,
    clock: Instant,
    pub burst_count: u32, // golpes con polvo (NATSUKI_DEBUG)
    pub want_trim: bool,
}

/// Un golpe nuevo. normal: hacia la pared; strength: px/s; k: escala de Natsuki.
fn make_burst(rng: &mut Rng, normal: PointF, strength: f64, k: f64) -> Burst {
    let f = ((strength / k - 140.0) / 1400.0).clamp(0.0, 1.0);
    let nl = normal.len();
    let n = if nl > 0.0 { normal / nl } else { PointF::new(0.0, 1.0) }; // hacia la pared
    let t = PointF::new(-n.y, n.x); // a lo largo de la pared
    let mut bits = Vec::with_capacity(24);

    // Nubes: salen a los dos lados pegadas a la pared; las de afuera, más chicas.
    let puffs = 6 + (6.0 * f) as usize;
    for i in 0..puffs {
        let side = if i % 2 == 1 { 1.0 } else { -1.0 };
        // repartidas parejo del centro hacia afuera
        let far = ((i / 2) as f64 + rng.f(0.1, 0.9)) / (puffs as f64 / 2.0).ceil();
        let lift = rng.f(0.05, 0.5) * (1.2 - far);
        let mut lobes = [(0.0, 0.0, 0.70); 4];
        let a0 = rng.f(0.0, std::f64::consts::TAU);
        for (j, l) in lobes[1..].iter_mut().enumerate() {
            let a = a0 + j as f64 * 2.1 + rng.f(-0.35, 0.35);
            *l = ((a.cos() * 0.5) as f32, (a.sin() * 0.42) as f32, rng.f(0.42, 0.58) as f32);
        }
        bits.push(Bit {
            kind: Kind::Puff,
            p: t * (side * (12.0 + 30.0 * far) * k) - n * (rng.f(0.0, 5.0) * k),
            v: (t * side - n * lift) * ((70.0 + (190.0 + 170.0 * f) * far) * k),
            r: (rng.f(13.0, 17.0) + 8.0 * f) * (1.0 - 0.45 * far) * k,
            life: rng.f(0.40, 0.58) + 0.16 * f,
            delay: 0.035 * far,
            rot: 0.0,
            lobes,
        });
    }
    if f > 0.25 {
        // Rayitas de impacto: abanico rasante a cada lado, para que ella no las tape.
        for side in [-1.0, 1.0] {
            for a in [0.35f64, 0.75, 1.1] {
                let dir = t * (side * a.cos()) - n * a.sin();
                bits.push(Bit {
                    kind: Kind::Streak,
                    p: dir * (46.0 * k),
                    v: dir * ((230.0 + 130.0 * f) * k),
                    r: rng.f(16.0, 22.0 + 8.0 * f) * k,
                    life: 0.2,
                    delay: 0.0,
                    rot: 0.0,
                    lobes: Default::default(),
                });
            }
        }
    }
    if f > 0.4 {
        for i in 0..if f > 0.75 { 4 } else { 2 } {
            let side = if i % 2 == 1 { 1.0 } else { -1.0 };
            bits.push(Bit {
                kind: Kind::Star,
                p: t * (side * 34.0 * k) - n * (8.0 * k),
                v: (t * (side * rng.f(130.0, 270.0)) - n * rng.f(150.0, 290.0)) * k,
                r: rng.f(8.0, 11.5) * k,
                life: rng.f(0.5, 0.68),
                delay: 0.02,
                rot: rng.f(0.0, 1.5),
                lobes: Default::default(),
            });
        }
    }
    Burst { t: 0.0, bits }
}

impl Burst {
    /// Avanza dt; false = ya se acabó.
    fn step(&mut self, dt: f64) -> bool {
        self.t += dt;
        let mut any = false;
        for b in &mut self.bits {
            if self.t < b.delay {
                any = true;
            } else if self.t - b.delay < b.life {
                any = true;
                b.p += b.v * dt;
                b.v *= (-(if b.kind == Kind::Puff { 5.5 } else { 3.2 }) * dt).exp(); // frena rápido
                if b.kind == Kind::Puff {
                    b.p += PointF::new(0.0, -14.0) * dt; // y sube tantito
                }
            }
        }
        any
    }

    fn draw(&self, c: &mut Canvas, o: PointF, k: f32) {
        let line = 2.0 * k;
        let alive = |kind| {
            self.bits.iter().filter_map(move |b| {
                let u = (self.t - b.delay) / b.life; // 0..1
                (b.kind == kind && (0.0..1.0).contains(&u)).then_some((b, u as f32))
            })
        };
        for (b, u) in alive(Kind::Streak) {
            // Nace en la punta, se estira y se recoge.
            let dir = b.v / b.v.len().max(1e-6);
            let len = b.r * (std::f32::consts::PI * (0.15 + 0.85 * u)).sin() as f64;
            let (p, q, half) = (o + b.p, o + b.p + dir * len, 2.6 * k * (1.0 - 0.6 * u));
            c.streak(p, q, half + 1.3 * k, LINE);
            c.streak(p, q, half, FILL);
        }
        // Primero TODOS los contornos y luego todos los rellenos: las nubes que se
        // tocan se vuelven una sola nube con un solo contorno.
        for fill in [false, true] {
            for (b, u) in alive(Kind::Puff) {
                // Se infla de golpe pasándose tantito (easeOutBack), crece despacio y
                // al final se encoge: la nube se rompe en bolitas.
                let q = (u / 0.35).min(1.0) - 1.0;
                let v = ((u - 0.45) / 0.55).max(0.0);
                let r = b.r as f32 * (1.0 + 2.7 * q * q * q + 1.7 * q * q) * (0.92 + 0.2 * u) * (1.0 - v * v);
                let at = o + b.p;
                let (x, y) = (at.x as f32, at.y as f32);
                let lobes = b.lobes.map(|(lx, ly, lr)| Disc { x: x + lx * r, y: y + ly * r, r: lr * r });
                if !fill {
                    // el contorno adelgaza con las bolitas chiquitas
                    let line = line.min(0.35 * r);
                    lobes.iter().for_each(|d| c.disc(Disc { r: d.r + line, ..*d }, None, LINE));
                } else {
                    // Luz de arriba a la izquierda: fuera de este círculo, sombra.
                    let lit = Disc { x: x - 0.2 * r, y: y - 0.34 * r, r: 0.92 * r };
                    lobes.iter().for_each(|d| c.disc(*d, None, SHADE));
                    lobes.iter().for_each(|d| c.disc(*d, Some(lit), FILL));
                }
            }
        }
        for (i, (b, u)) in alive(Kind::Star).enumerate() {
            let r = b.r as f32 * (u * 7.0).min(1.0) * (1.0 - u * u * u);
            let a = b.rot as f32 + 3.0 * u;
            let col = if i % 2 == 0 { PINK } else { YELLOW };
            c.star(o + b.p, r, 1.7 * k, a, col);
        }
    }
}

#[derive(Clone, Copy)]
struct Disc {
    x: f32,
    y: f32,
    r: f32,
}

impl Disc {
    /// Cuánto cubre al pixel centrado en (x, y): 0..1.
    fn cover(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (x - self.x, y - self.y);
        (0.5 + self.r - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
    }

    /// Tramo de x a menos de r + grow del centro, en el renglón y.
    fn span(&self, y: f32, grow: f32) -> (f32, f32) {
        let (dy, r) = (y - self.y, self.r + grow);
        let h2 = r * r - dy * dy;
        if r <= 0.0 || h2 <= 0.0 {
            return (f32::MAX, f32::MIN);
        }
        let h = h2.sqrt();
        (self.x - h, self.x + h)
    }
}

impl Dust {
    /// Crear DESPUÉS de Natsuki: así el polvo queda delante de ella.
    pub fn new(x: &mut X, k: f64, interval: Duration) -> Res<Dust> {
        let size = (2.0 * REACH * k).ceil() as i32;
        let mut slots = Vec::with_capacity(MAX_ALIVE);
        for _ in 0..MAX_ALIVE {
            let win = x.create_window(size as u16, size as u16, EventMask::EXPOSURE, "Natsuki (polvo)", false)?;
            x.set_input_transparent(win);
            x.move_window(win, PARK.0, PARK.1);
            x.conn.map_window(win)?;
            slots.push(Slot { win, center: PointF::default(), burst: None, last_drawn: Rect::default() });
        }
        Ok(Dust {
            gc: x.create_gc(slots[0].win)?,
            slots,
            k: k as f32,
            frame: Vec::new(),
            interval,
            size,
            next: None,
            clock: Instant::now(),
            burst_count: 0,
            want_trim: false,
        })
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.next
    }

    /// at: punto del golpe (px de pantalla); lo demás, como en `make_burst`.
    pub fn spawn(&mut self, x: &mut X, rng: &mut Rng, at: PointF, normal: PointF, strength: f64, k: f64) {
        let Some(i) = self.slots.iter().position(|s| s.burst.is_none()) else { return };
        if self.frame.is_empty() {
            self.frame = vec![0; (self.size * self.size) as usize];
        }
        let s = &mut self.slots[i];
        s.burst = Some(make_burst(rng, normal, strength, k));
        let half = (self.size / 2) as f64;
        let (wx, wy) = ((at.x - half).round(), (at.y - half).round());
        s.center = PointF::new(at.x - wx, at.y - wy);
        self.burst_count += 1;
        x.move_window(s.win, wx as i32, wy as i32); // está vacía: nada brinca
        self.paint(x, i);
        if self.next.is_none() {
            self.clock = Instant::now();
            self.next = Some(self.clock + self.interval);
        }
    }

    pub fn expose(&mut self, x: &mut X, win: Window) {
        if let Some(i) = self.slots.iter().position(|s| s.win == win && s.burst.is_some()) {
            self.paint(x, i);
        }
    }

    pub fn active(&self) -> bool {
        self.next.is_some()
    }

    /// with_pet: Natsuki acaba de dibujar un cuadro; el polvo va en ese mismo
    /// despertar en vez de tener su propio reloj desfasado (la mitad de despertares).
    /// Devuelve true si dibujó.
    pub fn tick(&mut self, now: Instant, x: &mut X, with_pet: bool) -> bool {
        let Some(due) = self.next else { return false };
        if due > now && !with_pet {
            return false;
        }
        if x.behind() {
            self.next = Some(now + self.interval);
            return false;
        }
        let dt = now.duration_since(self.clock).as_secs_f64().min(0.1);
        self.clock = now;
        let mut any = false;
        for i in 0..self.slots.len() {
            let s = &mut self.slots[i];
            let Some(b) = s.burst.as_mut() else { continue };
            let alive = b.step(dt);
            if !alive {
                s.burst = None;
            }
            any |= alive;
            self.paint(x, i); // si ya se acabó, esto la deja vacía
            if !alive {
                x.move_window(self.slots[i].win, PARK.0, PARK.1);
            }
        }
        self.next = any.then(|| now + self.interval);
        if !any {
            self.frame = Vec::new();
            self.want_trim = true;
        }
        true
    }

    fn paint(&mut self, x: &mut X, i: usize) {
        let s = &mut self.slots[i];
        let mut canvas = Canvas { px: &mut self.frame, w: self.size, dirty: Rect::default() };
        if let Some(b) = &s.burst {
            b.draw(&mut canvas, s.center, self.k);
        }
        let dirty = canvas.dirty;
        x.put(s.win, self.gc, &self.frame, self.size, dirty.united(&s.last_drawn));
        s.last_drawn = dirty;
        // Dejar la imagen en blanco para el siguiente.
        for row in self.frame.chunks_exact_mut(self.size as usize).skip(dirty.y as usize).take(dirty.h as usize) {
            row[dirty.x as usize..(dirty.x + dirty.w) as usize].fill(0);
        }
    }
}

#[inline(always)]
fn blend(p: &mut u32, col: [f32; 3], a: f32) {
    let d = p.to_le_bytes();
    let mix = |c: f32, d: u8| (c * a + d as f32 * (1.0 - a) + 0.5) as u8;
    *p = u32::from_le_bytes([mix(col[0], d[0]), mix(col[1], d[1]), mix(col[2], d[2]), mix(255.0, d[3])]);
}

/// Dibujo con suavizado directo sobre pixeles premultiplicados B G R A.
struct Canvas<'a> {
    px: &'a mut [u32],
    w: i32,
    /// Lo tocado hasta ahora (solo eso se sube a X).
    dirty: Rect,
}

impl Canvas<'_> {
    /// Recorre los pixeles de la caja [l, r] × [t, b]; f(x, y) da (color, opacidad).
    #[inline(always)]
    fn shade(&mut self, l: f32, t: f32, r: f32, b: f32, f: impl Fn(f32, f32) -> ([f32; 3], f32)) {
        let h = self.px.len() as i32 / self.w;
        let area = Rect::from_corners(l.floor() as i32, t.floor() as i32, r.ceil() as i32, b.ceil() as i32)
            .intersected(&Rect::new(0, 0, self.w, h));
        if area.is_empty() {
            return;
        }
        self.dirty = self.dirty.united(&area);
        for y in area.top()..=area.bottom() {
            let s = (y * self.w + area.x) as usize;
            for (i, p) in self.px[s..s + area.w as usize].iter_mut().enumerate() {
                let (col, a) = f((area.x + i as i32) as f32 + 0.5, y as f32 + 0.5);
                if a > 0.0 {
                    blend(p, col, a);
                }
            }
        }
    }

    /// Círculo suavizado, opcionalmente recortado por otro. Por renglón: el tramo de
    /// adentro se rellena de corrido y solo se calcula el pixel o dos de cada orilla.
    fn disc(&mut self, d: Disc, clip: Option<Disc>, col: [f32; 3]) {
        if d.r < 0.4 {
            return;
        }
        let h = self.px.len() as i32 / self.w;
        let m = d.r + 1.0;
        let area = Rect::from_corners((d.x - m) as i32, (d.y - m) as i32, (d.x + m) as i32, (d.y + m) as i32)
            .intersected(&Rect::new(0, 0, self.w, h));
        if area.is_empty() {
            return;
        }
        self.dirty = self.dirty.united(&area);
        let solid = u32::from_le_bytes([col[0] as u8, col[1] as u8, col[2] as u8, 255]);
        for y in area.top()..=area.bottom() {
            let fy = y as f32 + 0.5;
            let (mut l, mut r) = d.span(fy, 0.5);
            let (mut il, mut ir) = d.span(fy, -0.5);
            if let Some(c) = clip {
                let (o, i) = (c.span(fy, 0.5), c.span(fy, -0.5));
                (l, r) = (l.max(o.0), r.min(o.1));
                (il, ir) = (il.max(i.0), ir.min(i.1));
            }
            if l >= r {
                continue;
            }
            // Pixeles [a, z) tocados y [ia, iz) cubiertos del todo (por sus centros).
            let edge = |v: f32| ((v - 0.5).ceil() as i32).clamp(area.x, area.x + area.w);
            let (a, z) = (edge(l), edge(r));
            let (ia, iz) = if il < ir { (edge(il).clamp(a, z), edge(ir).clamp(a, z)) } else { (z, z) };
            let row = &mut self.px[(y * self.w) as usize..((y + 1) * self.w) as usize];
            row[ia as usize..iz.max(ia) as usize].fill(solid);
            for x in (a..ia).chain(iz.max(ia)..z) {
                let fx = x as f32 + 0.5;
                let cover = d.cover(fx, fy) * clip.map_or(1.0, |c| c.cover(fx, fy));
                blend(&mut row[x as usize], col, cover);
            }
        }
    }

    /// Rayita de impacto: segmento a → b, gordo en `a` y en punta en `b`.
    fn streak(&mut self, a: PointF, b: PointF, half: f32, col: [f32; 3]) {
        let (ax, ay, bx, by) = (a.x as f32, a.y as f32, b.x as f32, b.y as f32);
        let (dx, dy) = (bx - ax, by - ay);
        let inv = 1.0 / (dx * dx + dy * dy).max(1e-6);
        let m = half + 1.0;
        self.shade(ax.min(bx) - m, ay.min(by) - m, ax.max(bx) + m, ay.max(by) + m, |x, y| {
            let t = (((x - ax) * dx + (y - ay) * dy) * inv).clamp(0.0, 1.0);
            let (ex, ey) = (x - ax - t * dx, y - ay - t * dy);
            let d = (ex * ex + ey * ey).sqrt() - half * (1.0 - 0.7 * t);
            (col, (0.5 - d).clamp(0.0, 1.0))
        });
    }

    /// Estrellita de cuatro picos con contorno, girada `a` radianes.
    fn star(&mut self, c: PointF, r: f32, line: f32, a: f32, col: [f32; 3]) {
        if r < 1.0 {
            return;
        }
        let (cx, cy) = (c.x as f32, c.y as f32);
        let (s, co) = a.sin_cos();
        let m = r + 2.0 * line + 1.0;
        self.shade(cx - m, cy - m, cx + m, cy + m, |x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let (u, v) = ((dx * co + dy * s).abs(), (dy * co - dx * s).abs());
            // Rombo de lados hundidos, distancia aproximada.
            let d = 0.62 * (u + v + 2.2 * (u * v).sqrt() - r);
            let edge = (0.5 - d).clamp(0.0, 1.0);
            let cover = (0.5 - (d - line)).clamp(0.0, 1.0);
            ([0, 1, 2].map(|i| LINE[i] + (col[i] - LINE[i]) * edge), cover)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 1.0 / 60.0;

    /// Ningún golpe, por fuerte que sea, llega al borde de su ventana: si lo
    /// tocara, el polvo se vería cortado en línea recta.
    #[test]
    fn el_polvo_nunca_se_corta() {
        let mut rng = Rng::seeded();
        for k in [0.5f64, 1.0, 2.0] {
            let size = (2.0 * REACH * k).ceil() as i32;
            let mut px = vec![0u32; (size * size) as usize];
            for i in 0..60 {
                let a = i as f64 * 0.7;
                let mut b = make_burst(&mut rng, PointF::new(a.cos(), a.sin()), 9000.0, k);
                loop {
                    px.fill(0);
                    let mut c = Canvas { px: &mut px, w: size, dirty: Rect::default() };
                    let mid = (size / 2) as f64;
                    b.draw(&mut c, PointF::new(mid, mid), k as f32);
                    let e = size - 1;
                    let edge = (0..size).any(|j| [j, e * size + j, j * size, j * size + e].iter().any(|&q| px[q as usize] != 0));
                    let far = b.bits.iter().map(|b| (b.p.len() / k, b.kind as i32, b.r / k)).fold((0.0, 0, 0.0), |a, b| if b.0 > a.0 { b } else { a });
                    assert!(!edge, "golpe {i}, escala {k}, edad {:.2}: {far:?}", b.t);
                    if !b.step(DT) {
                        break;
                    }
                }
            }
        }
    }

    /// Costo de dibujar un cuadro y tira de muestra para verla:
    ///   POLVO_PNG=/ruta/tira.png cargo test --release -- --ignored --nocapture polvo_muestra
    #[test]
    #[ignore]
    fn polvo_muestra() {
        let mut rng = Rng::seeded();
        let (s, cols) = (300, 9);
        let mut sheet = tiny_skia::Pixmap::new(s as u32 * cols, s as u32 * 3).unwrap();
        for (row, (strength, bg)) in [(500.0, 32u8), (1000.0, 235), (1900.0, 32)].into_iter().enumerate() {
            let mut b = make_burst(&mut rng, PointF::new(0.0, 1.0), strength, 1.0);
            let mut px = vec![0u32; (s * s) as usize];
            let (mut spent, mut n) = (Duration::ZERO, 0);
            for frame in 0.. {
                // el mejor de varios intentos: la compu puede estar ocupada en otra cosa
                spent += (0..15).fold(Duration::MAX, |best, _| {
                    px.fill(0);
                    let t0 = Instant::now();
                    let mut c = Canvas { px: &mut px, w: s, dirty: Rect::default() };
                    b.draw(&mut c, PointF::new(150.0, 150.0), 1.0);
                    best.min(t0.elapsed())
                });
                n += 1;
                if frame % 5 == 1 && frame / 5 < cols as i32 {
                    let x0 = (frame / 5 * s) as usize;
                    let w = sheet.width() as usize;
                    for y in 0..s as usize {
                        for x in 0..s as usize {
                            let [b, g, r, a] = px[y * s as usize + x].to_le_bytes();
                            let over = |c: u8| c.saturating_add((bg as u32 * (255 - a as u32) / 255) as u8);
                            let q = ((row * s as usize + y) * w + x0 + x) * 4;
                            sheet.data_mut()[q..q + 4].copy_from_slice(&[over(r), over(g), over(b), 255]);
                        }
                    }
                }
                px.fill(0);
                if !b.step(DT) {
                    break;
                }
            }
            eprintln!("fuerza {strength}: {:?} por cuadro ({n} cuadros)", spent / n);
        }
        if let Some(p) = std::env::var_os("POLVO_PNG") {
            sheet.save_png(p).unwrap();
        }
    }
}

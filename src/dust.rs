//! Nubecitas de polvo estilo anime/caricatura en el punto del golpe.
//!
//! Igual que la 2.9: UNA sola ventana overlay que vive toda la sesión
//! (transparente y sin recibir el ratón). Cuando no hay polvo se queda vacía y
//! estacionada fuera de la pantalla: 0 % de CPU y ninguna ventana nueva para KWin.
//! Su imagen solo ocupa memoria mientras hay polvo volando.
//!
//! Las nubes se dibujan con fórmula (distancia a tres elipses) directo en la
//! imagen, sin trazos ni memoria nueva por cuadro.

use crate::geom::{PointF, Rect, RectF, Rng};
use crate::x11::{Res, X};
use std::time::{Duration, Instant};
use x11rb::protocol::xproto::{EventMask, Gcontext, Window};
use x11rb::protocol::xproto::ConnectionExt as _;

const MAX_ALIVE: usize = 6; // no más de unos cuantos golpes a la vez
const PARK: (i32, i32) = (-20000, -20000); // fuera de toda pantalla

// Colores (B, G, R): relleno y contorno de las nubes, y rayitas de impacto.
const FILL: [f32; 3] = [242.0, 248.0, 252.0];
const LINE: [f32; 3] = [190.0, 196.0, 214.0];
const STREAK: [f32; 3] = [255.0; 3];

#[derive(Clone, Copy)]
struct Puff {
    p: PointF, // relativo al centro del golpe
    v: PointF,
    r0: f64, // radio al nacer y al final
    r1: f64,
    life: f64, // segundos
    delay: f64,
    streak: bool, // rayita de impacto en vez de nube
}

struct Burst {
    origin: PointF, // centro del golpe (px de pantalla)
    half: f64,      // hasta dónde llega (px)
    t: f64,         // edad (s)
    puffs: [Puff; 13],
    n: usize,
}

pub struct Dust {
    win: Window,
    gc: Gcontext,
    k: f32,
    frame: Vec<u32>, // size × size; vacía cuando no hay polvo
    interval: Duration,
    size: i32,
    pos: (i32, i32),
    parked: bool,
    bursts: Vec<Burst>,
    next: Option<Instant>,
    clock: Instant,
    last_drawn: Rect,
    pub burst_count: u32, // golpes con polvo (NATSUKI_DEBUG)
    pub want_trim: bool,
}

impl Dust {
    /// Se crea una vez, después de mostrar a Natsuki (así el polvo queda encima).
    pub fn new(x: &mut X, k: f64, interval: Duration) -> Res<Dust> {
        // El golpe más grande llega a (70+60)·k px del centro; la ventana cabe uno
        // de esos con margen para que dos golpes cercanos compartan la ventana.
        let size = (2.0 * 130.0 * k * 1.5).ceil() as i32;
        let win = x.create_window(size as u16, size as u16, EventMask::EXPOSURE, "Natsuki (polvo)", false)?;
        x.set_input_transparent(win);
        let gc = x.create_gc(win)?;
        x.move_window(win, PARK.0, PARK.1);
        x.conn.map_window(win)?;
        Ok(Dust {
            win,
            gc,
            k: k as f32,
            frame: Vec::new(),
            interval,
            size,
            pos: PARK,
            parked: true,
            bursts: Vec::with_capacity(MAX_ALIVE),
            next: None,
            clock: Instant::now(),
            last_drawn: Rect::default(),
            burst_count: 0,
            want_trim: false,
        })
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.next
    }

    /// at: punto del golpe (px de pantalla); normal: hacia la pared;
    /// strength: qué tan fuerte fue (px/s); k: escala de Natsuki.
    pub fn spawn(&mut self, x: &mut X, rng: &mut Rng, at: PointF, normal: PointF, strength: f64, k: f64) {
        if self.bursts.len() >= MAX_ALIVE {
            return;
        }
        let f = ((strength / k - 140.0) / 1400.0).clamp(0.0, 1.0);
        let empty = Puff { p: PointF::default(), v: PointF::default(), r0: 0.0, r1: 0.0, life: 0.0, delay: 0.0, streak: false };
        let mut b = Burst {
            origin: PointF::new(at.x.trunc(), at.y.trunc()),
            half: ((70.0 + 60.0 * f) * k).ceil(),
            t: 0.0,
            puffs: [empty; 13],
            n: 0,
        };
        let nl = normal.len();
        let n = if nl > 0.0 { normal / nl } else { PointF::new(0.0, 1.0) }; // hacia la pared
        let t = PointF::new(-n.y, n.x); // a lo largo de la pared

        let puffs = 5 + (5.0 * f) as usize;
        for i in 0..puffs {
            let side = if i % 2 == 1 { 1.0 } else { -1.0 };
            let sp = rng.f(70.0, 150.0 + 140.0 * f) * k;
            // se abre a los lados y sale de la pared
            let mut dir = t * (side * rng.f(0.7, 1.0)) - n * rng.f(0.15, 0.6);
            dir = dir / dir.len();
            b.puffs[b.n] = Puff {
                p: t * (side * rng.f(0.0, 6.0) * k) - n * (rng.f(0.0, 4.0) * k),
                v: dir * sp,
                r0: rng.f(3.0, 5.0 + 2.0 * f) * k,
                r1: rng.f(9.0, 13.0 + 7.0 * f) * k,
                life: rng.f(0.35, 0.55 + 0.15 * f),
                delay: rng.f(0.0, 0.04),
                streak: false,
            };
            b.n += 1;
        }
        // Rayitas de impacto (las de los golpes en caricatura), solo si fue fuerte.
        if f > 0.25 {
            for i in 0..3 {
                let a = (i as f64 - 1.0) * 0.55;
                let dir = -n * a.cos() + t * a.sin();
                b.puffs[b.n] = Puff {
                    p: -n * (8.0 * k),
                    v: dir * (230.0 * k),
                    r0: 7.0 * k,
                    r1: 16.0 * k,
                    life: 0.18,
                    delay: 0.0,
                    streak: true,
                };
                b.n += 1;
            }
        }
        let origin = b.origin;
        if self.frame.is_empty() {
            self.frame = vec![0; (self.size * self.size) as usize];
        }
        self.bursts.push(b);
        self.burst_count += 1;

        // Colocar la ventana (solo se MUEVE; nunca se crea ni cambia de tamaño).
        let mut need = RectF::default();
        for x in &self.bursts {
            need = need.united(&RectF::new(x.origin.x - x.half, x.origin.y - x.half, 2.0 * x.half, 2.0 * x.half));
        }
        let cur = RectF::new(self.pos.0 as f64, self.pos.1 as f64, self.size as f64, self.size as f64);
        if self.parked || !cur.contains_rect(&need) {
            // Si todos caben, centra el conjunto; si no (golpes muy separados), el
            // golpe nuevo manda y a los viejos (ya desvaneciéndose) se les recorta.
            let s = self.size as f64;
            let want = if need.w <= s && need.h <= s { need.center() } else { origin };
            self.place(x, want);
        }
        if self.next.is_none() {
            self.clock = Instant::now();
            self.next = Some(self.clock + self.interval);
        }
    }

    fn place(&mut self, x: &mut X, want: PointF) {
        self.parked = false;
        let p = ((want.x - self.size as f64 / 2.0).round() as i32, (want.y - self.size as f64 / 2.0).round() as i32);
        if p != self.pos {
            self.pos = p;
            x.move_window(self.win, p.0, p.1);
            // Lo dibujado era de la posición vieja: repintarlo aquí mismo, para que
            // el polvo que ya volaba no brinque ni parpadee.
            self.paint(x);
        }
    }

    /// Sin polvo: vacía y fuera de la pantalla.
    fn park(&mut self, x: &mut X) {
        self.clear();
        x.put(self.win, self.gc, &self.frame, self.size, self.last_drawn);
        self.last_drawn = Rect::default();
        self.frame = Vec::new();
        self.pos = PARK;
        x.move_window(self.win, PARK.0, PARK.1);
        self.parked = true;
        self.bursts.shrink_to(MAX_ALIVE);
        self.want_trim = true;
    }

    pub fn expose(&mut self, x: &mut X, r: Rect) {
        // Estacionada no hay imagen: el fondo transparente ya es lo correcto.
        if !self.frame.is_empty() {
            x.put(self.win, self.gc, &self.frame, self.size, r);
        }
    }

    pub fn active(&self) -> bool {
        self.next.is_some()
    }

    /// Borra lo último que se dibujó.
    fn clear(&mut self) {
        let r = self.last_drawn;
        for row in self.frame.chunks_exact_mut(self.size as usize).skip(r.y as usize).take(r.h as usize) {
            row[r.x as usize..(r.x + r.w) as usize].fill(0);
        }
    }

    /// with_pet: Natsuki acaba de dibujar un cuadro; el polvo va en ese mismo
    /// despertar en vez de tener su propio reloj desfasado (la mitad de despertares).
    pub fn tick(&mut self, now: Instant, x: &mut X, with_pet: bool) {
        let Some(due) = self.next else { return };
        if due > now && !with_pet {
            return;
        }
        let dt = now.duration_since(self.clock).as_secs_f64().min(0.05);
        self.clock = now;
        self.bursts.retain_mut(|b| {
            b.t += dt;
            let mut any = false;
            for pf in &mut b.puffs[..b.n] {
                if b.t < pf.delay {
                    any = true;
                    continue;
                }
                if b.t - pf.delay > pf.life {
                    continue;
                }
                any = true;
                pf.p += pf.v * dt;
                pf.v *= (-(if pf.streak { 3.0 } else { 5.5 }) * dt).exp(); // el polvo frena rápido
                if !pf.streak {
                    pf.p += PointF::new(0.0, -12.0) * dt; // y sube tantito
                }
            }
            any
        });
        if self.bursts.is_empty() {
            self.next = None;
            self.park(x);
            return;
        }
        self.next = Some(now + self.interval);
        self.paint(x);
    }

    fn paint(&mut self, x: &mut X) {
        self.clear();
        let top_left = PointF::new(self.pos.0 as f64, self.pos.1 as f64);
        let mut canvas = Canvas { px: &mut self.frame, w: self.size, dirty: Rect::default() };
        for b in &self.bursts {
            let o = b.origin - top_left;
            for pf in &b.puffs[..b.n] {
                let age = b.t - pf.delay;
                if age < 0.0 || age > pf.life {
                    continue;
                }
                let u = age / pf.life; // 0..1
                let ease = 1.0 - (1.0 - u) * (1.0 - u);
                let r = pf.r0 + (pf.r1 - pf.r0) * ease;
                let alpha = if u < 0.6 { 1.0 } else { 1.0 - (u - 0.6) / 0.4 };
                let c = o + pf.p;
                if pf.streak {
                    let len = pf.v.len();
                    let dir = if len > 0.0 { pf.v / len } else { PointF::new(0.0, -1.0) };
                    canvas.streak(c, c + dir * r, 1.25 * self.k, 0.9 * alpha as f32);
                } else {
                    canvas.puff(c, r as f32, 1.6 * self.k, 0.93 * alpha as f32);
                }
            }
        }
        let dirty = canvas.dirty;
        let put = dirty.united(&self.last_drawn);
        self.last_drawn = dirty;
        x.put(self.win, self.gc, &self.frame, self.size, put);
    }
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
                    let d = p.to_le_bytes();
                    let mix = |c: f32, d: u8| (c * a + d as f32 * (1.0 - a) + 0.5) as u8;
                    *p = u32::from_le_bytes([mix(col[0], d[0]), mix(col[1], d[1]), mix(col[2], d[2]), mix(255.0, d[3])]);
                }
            }
        }
    }

    /// Nube de tres bolitas con UN solo contorno alrededor de las tres.
    fn puff(&mut self, c: PointF, r: f32, line: f32, alpha: f32) {
        let (cx, cy) = (c.x as f32, c.y as f32);
        // centro y radios de cada bolita, relativos a c
        let ov = [(0.0, 0.0, r, r * 0.85), (r * 0.55, -r * 0.35, r * 0.62, r * 0.55), (-r * 0.5, -r * 0.25, r * 0.55, r * 0.5)];
        let inv = ov.map(|(ox, oy, rx, ry)| (cx + ox, cy + oy, 1.0 / rx, 1.0 / ry));
        let m = line + 1.0;
        self.shade(cx - 1.05 * r - m, cy - 0.9 * r - m, cx + 1.17 * r + m, cy + 0.85 * r + m, |x, y| {
            // Distancia (aprox.) al borde de la unión: negativa adentro.
            let mut d = f32::MAX;
            for (ex, ey, ix, iy) in inv {
                let (px, py) = ((x - ex) * ix, (y - ey) * iy);
                let l2 = px * px + py * py;
                let (gx, gy) = (px * ix, py * iy);
                let g2 = gx * gx + gy * gy;
                // k0·(k0 − 1)/k1, con k0 = |p/r| y k1 = |p/r²|
                let di = if g2 > 1e-12 { (l2 - l2.sqrt()) / g2.sqrt() } else { -r };
                d = d.min(di);
            }
            let cover = (0.5 - (d - line)).clamp(0.0, 1.0);
            let fill = (0.5 - d).clamp(0.0, 1.0);
            let col = [0, 1, 2].map(|i| LINE[i] + (FILL[i] - LINE[i]) * fill);
            (col, cover * alpha)
        });
    }

    /// Rayita de impacto: segmento de a → b con puntas redondas.
    fn streak(&mut self, a: PointF, b: PointF, half: f32, alpha: f32) {
        let (ax, ay, bx, by) = (a.x as f32, a.y as f32, b.x as f32, b.y as f32);
        let (dx, dy) = (bx - ax, by - ay);
        let inv = 1.0 / (dx * dx + dy * dy).max(1e-6);
        let m = half + 1.0;
        self.shade(ax.min(bx) - m, ay.min(by) - m, ax.max(bx) + m, ay.max(by) + m, |x, y| {
            let t = (((x - ax) * dx + (y - ay) * dy) * inv).clamp(0.0, 1.0);
            let (ex, ey) = (x - ax - t * dx, y - ay - t * dy);
            let d = (ex * ex + ey * ey).sqrt() - half;
            (STREAK, (0.5 - d).clamp(0.0, 1.0) * alpha)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Costo por cuadro, y que el polvo nunca se salga de lo que se sube a X.
    ///   DISPLAY=:99 cargo test --release -- --ignored --nocapture polvo
    #[test]
    #[ignore]
    fn polvo_costo_y_limites() {
        let mut x = X::connect().unwrap();
        let dt = Duration::from_micros(16_667);
        let mut d = Dust::new(&mut x, 1.0, dt).unwrap();
        let mut rng = Rng::seeded();
        for golpes in [1, 3] {
            let (mut total, mut n) = (Duration::ZERO, 0);
            for _ in 0..20 {
                for i in 0..golpes {
                    d.spawn(&mut x, &mut rng, PointF::new(500.0 + 20.0 * i as f64, 500.0), PointF::new(0.0, 1.0), 1600.0, 1.0);
                }
                while let Some(due) = d.next {
                    d.clock = due - dt;
                    let t0 = Instant::now();
                    d.tick(due, &mut x, false);
                    total += t0.elapsed();
                    n += 1;
                    for (i, _) in d.frame.iter().enumerate().filter(|(_, p)| **p != 0) {
                        assert!(d.last_drawn.contains(i as i32 % d.size, i as i32 / d.size));
                    }
                }
                assert!(d.frame.is_empty(), "sin polvo no debe quedar imagen en memoria");
            }
            eprintln!("polvo con {golpes} golpe(s): {:?} por cuadro", total / n);
        }
    }
}

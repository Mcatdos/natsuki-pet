//! box2d-lite de Erin Catto (MIT, ver LICENSE-box2d-lite), portado a Rust.
//!
//! Igual que la versión en C++ que usaba Natsuki Pet 2.x, con sus cambios:
//!  - `Body::restitution` y `Arbiter::restitution`: rebote en los choques.
//!  - `Body::shapes` + `collide_compound()`: un cuerpo hecho de varias cajas
//!    (la silueta de Natsuki); hasta 8 puntos de contacto por pareja.
//!  - `Body::no_collide`: cuerpos que no chocan (el pivote del ratón).
//!
//! Diferencia con el original: el mundo es DUEÑO de sus cuerpos y uniones
//! (vectores con índices, sin punteros sueltos), así que no hay forma de que
//! queden cuerpos colgando: al soltar el `World` se va todo.

use std::collections::BTreeMap;
use std::ops::{Add, AddAssign, Mul, MulAssign, Neg, Sub, SubAssign};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    pub fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
    fn abs(self) -> Self {
        Self::new(self.x.abs(), self.y.abs())
    }
}
impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x + o.x, self.y + o.y)
    }
}
impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x - o.x, self.y - o.y)
    }
}
impl Neg for Vec2 {
    type Output = Vec2;
    fn neg(self) -> Vec2 {
        Vec2::new(-self.x, -self.y)
    }
}
impl Mul<Vec2> for f32 {
    type Output = Vec2;
    fn mul(self, v: Vec2) -> Vec2 {
        Vec2::new(self * v.x, self * v.y)
    }
}
impl AddAssign for Vec2 {
    fn add_assign(&mut self, o: Vec2) {
        self.x += o.x;
        self.y += o.y;
    }
}
impl SubAssign for Vec2 {
    fn sub_assign(&mut self, o: Vec2) {
        self.x -= o.x;
        self.y -= o.y;
    }
}
impl MulAssign<f32> for Vec2 {
    fn mul_assign(&mut self, a: f32) {
        self.x *= a;
        self.y *= a;
    }
}

#[inline]
fn dot(a: Vec2, b: Vec2) -> f32 {
    a.x * b.x + a.y * b.y
}
#[inline]
fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}
#[inline]
fn cross_vs(a: Vec2, s: f32) -> Vec2 {
    Vec2::new(s * a.y, -s * a.x)
}
#[inline]
fn cross_sv(s: f32, a: Vec2) -> Vec2 {
    Vec2::new(-s * a.y, s * a.x)
}
#[inline]
fn sign(x: f32) -> f32 {
    if x < 0.0 {
        -1.0
    } else {
        1.0
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Mat22 {
    col1: Vec2,
    col2: Vec2,
}

impl Mat22 {
    fn rot(angle: f32) -> Self {
        let (s, c) = angle.sin_cos();
        Self { col1: Vec2::new(c, s), col2: Vec2::new(-s, c) }
    }
    fn transpose(self) -> Self {
        Self { col1: Vec2::new(self.col1.x, self.col2.x), col2: Vec2::new(self.col1.y, self.col2.y) }
    }
    fn invert(self) -> Self {
        let (a, b, c, d) = (self.col1.x, self.col2.x, self.col1.y, self.col2.y);
        let mut det = a * d - b * c;
        // En el original es un assert; aquí, si llegara a pasar, mejor no explotar.
        if det == 0.0 {
            return Self::default();
        }
        det = 1.0 / det;
        Self { col1: Vec2::new(det * d, -det * c), col2: Vec2::new(-det * b, det * a) }
    }
    fn mv(self, v: Vec2) -> Vec2 {
        Vec2::new(self.col1.x * v.x + self.col2.x * v.y, self.col1.y * v.x + self.col2.y * v.y)
    }
    fn mm(self, b: Mat22) -> Mat22 {
        Mat22 { col1: self.mv(b.col1), col2: self.mv(b.col2) }
    }
    fn abs(self) -> Self {
        Self { col1: self.col1.abs(), col2: self.col2.abs() }
    }
    fn add(self, b: Mat22) -> Mat22 {
        Mat22 { col1: self.col1 + b.col1, col2: self.col2 + b.col2 }
    }
}

/// Una caja de un cuerpo compuesto, relativa al centro del cuerpo (sin rotar).
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub offset: Vec2,
    pub width: Vec2,
}

#[derive(Clone, Debug)]
#[allow(dead_code)] // mass e i: igual que el original, aunque solo se usen sus inversos
pub struct Body {
    pub position: Vec2,
    pub rotation: f32,
    pub velocity: Vec2,
    pub angular_velocity: f32,
    pub force: Vec2,
    pub torque: f32,
    pub width: Vec2,
    pub friction: f32,
    pub restitution: f32,
    pub no_collide: bool,
    /// Vacío = una sola caja de tamaño `width`.
    pub shapes: Vec<Shape>,
    pub mass: f32,
    pub inv_mass: f32,
    pub i: f32,
    pub inv_i: f32,
}

impl Body {
    /// `Body::Set` del original. `mass = f32::MAX` = cuerpo fijo.
    pub fn new(width: Vec2, mass: f32) -> Self {
        let (inv_mass, i, inv_i) = if mass < f32::MAX {
            let i = mass * (width.x * width.x + width.y * width.y) / 12.0;
            (1.0 / mass, i, 1.0 / i)
        } else {
            (0.0, f32::MAX, 0.0)
        };
        Self {
            position: Vec2::default(),
            rotation: 0.0,
            velocity: Vec2::default(),
            angular_velocity: 0.0,
            force: Vec2::default(),
            torque: 0.0,
            width,
            friction: 0.2,
            restitution: 0.0,
            no_collide: false,
            shapes: Vec::new(),
            mass,
            inv_mass,
            i,
            inv_i,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FeaturePair {
    in_edge1: u8,
    out_edge1: u8,
    in_edge2: u8,
    out_edge2: u8,
}

impl FeaturePair {
    fn flip(&mut self) {
        std::mem::swap(&mut self.in_edge1, &mut self.in_edge2);
        std::mem::swap(&mut self.out_edge1, &mut self.out_edge2);
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Contact {
    pub position: Vec2,
    pub normal: Vec2,
    r1: Vec2,
    r2: Vec2,
    pub separation: f32,
    /// Impulso normal acumulado.
    pub pn: f32,
    pt: f32,
    pnb: f32,
    mass_normal: f32,
    mass_tangent: f32,
    bias: f32,
    feature: FeaturePair,
}

pub const MAX_POINTS: usize = 8;

#[derive(Clone, Debug)]
pub struct Arbiter {
    pub contacts: [Contact; MAX_POINTS],
    pub num_contacts: usize,
    pub body1: usize,
    pub body2: usize,
    friction: f32,
    restitution: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Joint {
    m: Mat22,
    local_anchor1: Vec2,
    local_anchor2: Vec2,
    r1: Vec2,
    r2: Vec2,
    bias: Vec2,
    p: Vec2,
    pub body1: usize,
    pub body2: usize,
    pub bias_factor: f32,
    pub softness: f32,
    /// Impulso máximo por paso: sin tope, un pin que jala contra una pared acumula
    /// fuerza hasta que el cuerpo sale disparado dando vueltas.
    pub max_impulse: f32,
}

const ACCUMULATE_IMPULSES: bool = true;
const WARM_STARTING: bool = true;
const POSITION_CORRECTION: bool = true;

/// Presta dos cuerpos distintos a la vez (i != j).
fn two_mut(v: &mut [Body], i: usize, j: usize) -> (&mut Body, &mut Body) {
    debug_assert_ne!(i, j);
    if i < j {
        let (a, b) = v.split_at_mut(j);
        (&mut a[i], &mut b[0])
    } else {
        let (a, b) = v.split_at_mut(i);
        (&mut b[0], &mut a[j])
    }
}

pub struct World {
    pub bodies: Vec<Body>,
    pub joints: Vec<Joint>,
    pub arbiters: BTreeMap<(usize, usize), Arbiter>,
    gravity: Vec2,
    iterations: usize,
}

impl World {
    pub fn new(gravity: Vec2, iterations: usize) -> Self {
        Self { bodies: Vec::new(), joints: Vec::new(), arbiters: BTreeMap::new(), gravity, iterations }
    }

    pub fn add(&mut self, b: Body) -> usize {
        self.bodies.push(b);
        self.bodies.len() - 1
    }

    pub fn add_joint(&mut self, b1: usize, b2: usize, anchor: Vec2) -> usize {
        let (bb1, bb2) = (&self.bodies[b1], &self.bodies[b2]);
        let rot1t = Mat22::rot(bb1.rotation).transpose();
        let rot2t = Mat22::rot(bb2.rotation).transpose();
        self.joints.push(Joint {
            local_anchor1: rot1t.mv(anchor - bb1.position),
            local_anchor2: rot2t.mv(anchor - bb2.position),
            body1: b1,
            body2: b2,
            max_impulse: f32::MAX,
            bias_factor: 0.2,
            softness: 0.0,
            ..Default::default()
        });
        self.joints.len() - 1
    }

    fn broad_phase(&mut self) {
        let n = self.bodies.len();
        for i in 0..n {
            for j in i + 1..n {
                let (bi, bj) = (&self.bodies[i], &self.bodies[j]);
                if bi.inv_mass == 0.0 && bj.inv_mass == 0.0 {
                    continue;
                }
                if bi.no_collide || bj.no_collide {
                    continue;
                }
                let mut contacts = [Contact::default(); MAX_POINTS];
                let num = collide_compound(&mut contacts, bi, bj);
                let key = (i, j);
                if num > 0 {
                    match self.arbiters.get_mut(&key) {
                        Some(arb) => arb.update(&contacts[..num]),
                        None => {
                            self.arbiters.insert(
                                key,
                                Arbiter {
                                    contacts,
                                    num_contacts: num,
                                    body1: i,
                                    body2: j,
                                    friction: (bi.friction * bj.friction).sqrt(),
                                    restitution: bi.restitution.max(bj.restitution),
                                },
                            );
                        }
                    }
                } else {
                    self.arbiters.remove(&key);
                }
            }
        }
    }

    pub fn step(&mut self, dt: f32) {
        let inv_dt = if dt > 0.0 { 1.0 / dt } else { 0.0 };
        self.broad_phase();

        for b in &mut self.bodies {
            if b.inv_mass == 0.0 {
                continue;
            }
            b.velocity += dt * (self.gravity + b.inv_mass * b.force);
            b.angular_velocity += dt * b.inv_i * b.torque;
        }

        for arb in self.arbiters.values_mut() {
            let (b1, b2) = two_mut(&mut self.bodies, arb.body1, arb.body2);
            arb.pre_step(b1, b2, inv_dt);
        }
        for j in &mut self.joints {
            let (b1, b2) = two_mut(&mut self.bodies, j.body1, j.body2);
            j.pre_step(b1, b2, inv_dt);
        }

        for _ in 0..self.iterations {
            for arb in self.arbiters.values_mut() {
                let (b1, b2) = two_mut(&mut self.bodies, arb.body1, arb.body2);
                arb.apply_impulse(b1, b2);
            }
            for j in &mut self.joints {
                let (b1, b2) = two_mut(&mut self.bodies, j.body1, j.body2);
                j.apply_impulse(b1, b2);
            }
        }

        for b in &mut self.bodies {
            b.position += dt * b.velocity;
            b.rotation += dt * b.angular_velocity;
            b.force = Vec2::default();
            b.torque = 0.0;
        }
    }
}

impl Arbiter {
    fn update(&mut self, new_contacts: &[Contact]) {
        let mut merged = [Contact::default(); MAX_POINTS];
        for (i, c_new) in new_contacts.iter().enumerate() {
            let old = self.contacts[..self.num_contacts].iter().find(|c| c.feature == c_new.feature);
            merged[i] = *c_new;
            if let Some(c_old) = old {
                if WARM_STARTING {
                    merged[i].pn = c_old.pn;
                    merged[i].pt = c_old.pt;
                    merged[i].pnb = c_old.pnb;
                } else {
                    merged[i].pn = 0.0;
                    merged[i].pt = 0.0;
                    merged[i].pnb = 0.0;
                }
            }
        }
        self.contacts[..new_contacts.len()].copy_from_slice(&merged[..new_contacts.len()]);
        self.num_contacts = new_contacts.len();
    }

    fn pre_step(&mut self, b1: &mut Body, b2: &mut Body, inv_dt: f32) {
        const ALLOWED_PENETRATION: f32 = 0.01;
        let bias_factor = if POSITION_CORRECTION { 0.2 } else { 0.0 };
        for c in &mut self.contacts[..self.num_contacts] {
            let r1 = c.position - b1.position;
            let r2 = c.position - b2.position;

            let rn1 = dot(r1, c.normal);
            let rn2 = dot(r2, c.normal);
            let mut k_normal = b1.inv_mass + b2.inv_mass;
            k_normal += b1.inv_i * (dot(r1, r1) - rn1 * rn1) + b2.inv_i * (dot(r2, r2) - rn2 * rn2);
            c.mass_normal = 1.0 / k_normal;

            let tangent = cross_vs(c.normal, 1.0);
            let rt1 = dot(r1, tangent);
            let rt2 = dot(r2, tangent);
            let mut k_tangent = b1.inv_mass + b2.inv_mass;
            k_tangent += b1.inv_i * (dot(r1, r1) - rt1 * rt1) + b2.inv_i * (dot(r2, r2) - rt2 * rt2);
            c.mass_tangent = 1.0 / k_tangent;

            c.bias = -bias_factor * inv_dt * (c.separation + ALLOWED_PENETRATION).min(0.0);

            // Restitución (Natsuki Pet): si chocan rápido, la velocidad de salida
            // buscada es -e · velocidad de entrada.
            {
                let dv = b2.velocity + cross_sv(b2.angular_velocity, r2)
                    - b1.velocity
                    - cross_sv(b1.angular_velocity, r1);
                let vn = dot(dv, c.normal);
                const RESTITUTION_THRESHOLD: f32 = 1.0;
                if vn < -RESTITUTION_THRESHOLD {
                    c.bias = c.bias.max(-self.restitution * vn);
                }
            }

            if ACCUMULATE_IMPULSES {
                let p = c.pn * c.normal + c.pt * tangent;
                b1.velocity -= b1.inv_mass * p;
                b1.angular_velocity -= b1.inv_i * cross(r1, p);
                b2.velocity += b2.inv_mass * p;
                b2.angular_velocity += b2.inv_i * cross(r2, p);
            }
        }
    }

    fn apply_impulse(&mut self, b1: &mut Body, b2: &mut Body) {
        for c in &mut self.contacts[..self.num_contacts] {
            c.r1 = c.position - b1.position;
            c.r2 = c.position - b2.position;

            let mut dv = b2.velocity + cross_sv(b2.angular_velocity, c.r2)
                - b1.velocity
                - cross_sv(b1.angular_velocity, c.r1);
            let vn = dot(dv, c.normal);
            let mut d_pn = c.mass_normal * (-vn + c.bias);
            if ACCUMULATE_IMPULSES {
                let pn0 = c.pn;
                c.pn = (pn0 + d_pn).max(0.0);
                d_pn = c.pn - pn0;
            } else {
                d_pn = d_pn.max(0.0);
            }
            let pn = d_pn * c.normal;
            b1.velocity -= b1.inv_mass * pn;
            b1.angular_velocity -= b1.inv_i * cross(c.r1, pn);
            b2.velocity += b2.inv_mass * pn;
            b2.angular_velocity += b2.inv_i * cross(c.r2, pn);

            dv = b2.velocity + cross_sv(b2.angular_velocity, c.r2)
                - b1.velocity
                - cross_sv(b1.angular_velocity, c.r1);
            let tangent = cross_vs(c.normal, 1.0);
            let vt = dot(dv, tangent);
            let mut d_pt = c.mass_tangent * (-vt);
            if ACCUMULATE_IMPULSES {
                let max_pt = self.friction * c.pn;
                let old = c.pt;
                c.pt = (old + d_pt).clamp(-max_pt, max_pt);
                d_pt = c.pt - old;
            } else {
                let max_pt = self.friction * d_pn;
                d_pt = d_pt.clamp(-max_pt, max_pt);
            }
            let pt = d_pt * tangent;
            b1.velocity -= b1.inv_mass * pt;
            b1.angular_velocity -= b1.inv_i * cross(c.r1, pt);
            b2.velocity += b2.inv_mass * pt;
            b2.angular_velocity += b2.inv_i * cross(c.r2, pt);
        }
    }
}

impl Joint {
    fn pre_step(&mut self, b1: &mut Body, b2: &mut Body, inv_dt: f32) {
        let rot1 = Mat22::rot(b1.rotation);
        let rot2 = Mat22::rot(b2.rotation);
        self.r1 = rot1.mv(self.local_anchor1);
        self.r2 = rot2.mv(self.local_anchor2);
        let (r1, r2) = (self.r1, self.r2);

        let im = b1.inv_mass + b2.inv_mass;
        let k1 = Mat22 { col1: Vec2::new(im, 0.0), col2: Vec2::new(0.0, im) };
        let k2 = Mat22 {
            col1: Vec2::new(b1.inv_i * r1.y * r1.y, -b1.inv_i * r1.x * r1.y),
            col2: Vec2::new(-b1.inv_i * r1.x * r1.y, b1.inv_i * r1.x * r1.x),
        };
        let k3 = Mat22 {
            col1: Vec2::new(b2.inv_i * r2.y * r2.y, -b2.inv_i * r2.x * r2.y),
            col2: Vec2::new(-b2.inv_i * r2.x * r2.y, b2.inv_i * r2.x * r2.x),
        };
        let mut k = k1.add(k2).add(k3);
        k.col1.x += self.softness;
        k.col2.y += self.softness;
        self.m = k.invert();

        let dp = (b2.position + r2) - (b1.position + r1);
        self.bias = if POSITION_CORRECTION { (-self.bias_factor * inv_dt) * dp } else { Vec2::default() };

        if WARM_STARTING {
            let p = self.p;
            b1.velocity -= b1.inv_mass * p;
            b1.angular_velocity -= b1.inv_i * cross(r1, p);
            b2.velocity += b2.inv_mass * p;
            b2.angular_velocity += b2.inv_i * cross(r2, p);
        } else {
            self.p = Vec2::default();
        }
    }

    fn apply_impulse(&mut self, b1: &mut Body, b2: &mut Body) {
        let dv = b2.velocity + cross_sv(b2.angular_velocity, self.r2)
            - b1.velocity
            - cross_sv(b1.angular_velocity, self.r1);
        let old = self.p;
        self.p += self.m.mv(self.bias - dv - self.softness * self.p);
        let len = self.p.length();
        if len > self.max_impulse {
            self.p *= self.max_impulse / len;
        }
        let impulse = self.p - old;
        b1.velocity -= b1.inv_mass * impulse;
        b1.angular_velocity -= b1.inv_i * cross(self.r1, impulse);
        b2.velocity += b2.inv_mass * impulse;
        b2.angular_velocity += b2.inv_i * cross(self.r2, impulse);
    }
}

// --- Colisión caja contra caja (Collide.cpp) --------------------------------

//        ^ y
//        |
//        e1
//   v2 ------ v1
//    |        |
// e2 |        | e4  --> x
//    |        |
//   v3 ------ v4
//        e3
const NO_EDGE: u8 = 0;
const EDGE1: u8 = 1;
const EDGE2: u8 = 2;
const EDGE3: u8 = 3;
const EDGE4: u8 = 4;

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    FaceAX,
    FaceAY,
    FaceBX,
    FaceBY,
}

#[derive(Clone, Copy, Default)]
struct ClipVertex {
    v: Vec2,
    fp: FeaturePair,
}

/// Una caja suelta: posición, rotación y tamaño completo.
#[derive(Clone, Copy)]
struct BoxGeom {
    position: Vec2,
    rotation: f32,
    width: Vec2,
}

fn clip_segment_to_line(v_out: &mut [ClipVertex; 2], v_in: &[ClipVertex; 2], normal: Vec2, offset: f32, clip_edge: u8) -> usize {
    let mut num_out = 0;
    let d0 = dot(normal, v_in[0].v) - offset;
    let d1 = dot(normal, v_in[1].v) - offset;
    if d0 <= 0.0 {
        v_out[num_out] = v_in[0];
        num_out += 1;
    }
    if d1 <= 0.0 {
        v_out[num_out] = v_in[1];
        num_out += 1;
    }
    if d0 * d1 < 0.0 {
        let interp = d0 / (d0 - d1);
        let v = v_in[0].v + interp * (v_in[1].v - v_in[0].v);
        let mut cv = if d0 > 0.0 { v_in[0] } else { v_in[1] };
        cv.v = v;
        if d0 > 0.0 {
            cv.fp.in_edge1 = clip_edge;
            cv.fp.in_edge2 = NO_EDGE;
        } else {
            cv.fp.out_edge1 = clip_edge;
            cv.fp.out_edge2 = NO_EDGE;
        }
        // Como en el original: con un punto detrás y otro delante, num_out vale 1 aquí.
        v_out[num_out.min(1)] = cv;
        num_out += 1;
    }
    num_out
}

fn compute_incident_edge(c: &mut [ClipVertex; 2], h: Vec2, pos: Vec2, rot: Mat22, normal: Vec2) {
    let n = -(rot.transpose().mv(normal));
    let n_abs = n.abs();
    if n_abs.x > n_abs.y {
        if sign(n.x) > 0.0 {
            c[0].v = Vec2::new(h.x, -h.y);
            c[0].fp.in_edge2 = EDGE3;
            c[0].fp.out_edge2 = EDGE4;
            c[1].v = Vec2::new(h.x, h.y);
            c[1].fp.in_edge2 = EDGE4;
            c[1].fp.out_edge2 = EDGE1;
        } else {
            c[0].v = Vec2::new(-h.x, h.y);
            c[0].fp.in_edge2 = EDGE1;
            c[0].fp.out_edge2 = EDGE2;
            c[1].v = Vec2::new(-h.x, -h.y);
            c[1].fp.in_edge2 = EDGE2;
            c[1].fp.out_edge2 = EDGE3;
        }
    } else if sign(n.y) > 0.0 {
        c[0].v = Vec2::new(h.x, h.y);
        c[0].fp.in_edge2 = EDGE4;
        c[0].fp.out_edge2 = EDGE1;
        c[1].v = Vec2::new(-h.x, h.y);
        c[1].fp.in_edge2 = EDGE1;
        c[1].fp.out_edge2 = EDGE2;
    } else {
        c[0].v = Vec2::new(-h.x, -h.y);
        c[0].fp.in_edge2 = EDGE2;
        c[0].fp.out_edge2 = EDGE3;
        c[1].v = Vec2::new(h.x, -h.y);
        c[1].fp.in_edge2 = EDGE3;
        c[1].fp.out_edge2 = EDGE4;
    }
    c[0].v = pos + rot.mv(c[0].v);
    c[1].v = pos + rot.mv(c[1].v);
}

/// La normal va de A hacia B. Devuelve cuántos contactos escribió (0..=2).
fn collide(contacts: &mut [Contact; 2], a: &BoxGeom, b: &BoxGeom) -> usize {
    let h_a = 0.5 * a.width;
    let h_b = 0.5 * b.width;
    let (pos_a, pos_b) = (a.position, b.position);
    let rot_a = Mat22::rot(a.rotation);
    let rot_b = Mat22::rot(b.rotation);
    let rot_at = rot_a.transpose();
    let rot_bt = rot_b.transpose();

    let dp = pos_b - pos_a;
    let d_a = rot_at.mv(dp);
    let d_b = rot_bt.mv(dp);

    let c = rot_at.mm(rot_b);
    let abs_c = c.abs();
    let abs_ct = abs_c.transpose();

    let face_a = d_a.abs() - h_a - abs_c.mv(h_b);
    if face_a.x > 0.0 || face_a.y > 0.0 {
        return 0;
    }
    let face_b = d_b.abs() - abs_ct.mv(h_a) - h_b;
    if face_b.x > 0.0 || face_b.y > 0.0 {
        return 0;
    }

    let mut axis = Axis::FaceAX;
    let mut separation = face_a.x;
    let mut normal = if d_a.x > 0.0 { rot_a.col1 } else { -rot_a.col1 };
    const RELATIVE_TOL: f32 = 0.95;
    const ABSOLUTE_TOL: f32 = 0.01;
    if face_a.y > RELATIVE_TOL * separation + ABSOLUTE_TOL * h_a.y {
        axis = Axis::FaceAY;
        separation = face_a.y;
        normal = if d_a.y > 0.0 { rot_a.col2 } else { -rot_a.col2 };
    }
    if face_b.x > RELATIVE_TOL * separation + ABSOLUTE_TOL * h_b.x {
        axis = Axis::FaceBX;
        separation = face_b.x;
        normal = if d_b.x > 0.0 { rot_b.col1 } else { -rot_b.col1 };
    }
    if face_b.y > RELATIVE_TOL * separation + ABSOLUTE_TOL * h_b.y {
        axis = Axis::FaceBY;
        normal = if d_b.y > 0.0 { rot_b.col2 } else { -rot_b.col2 };
    }

    let mut incident = [ClipVertex::default(); 2];
    let (front_normal, front, side_normal, neg_side, pos_side, neg_edge, pos_edge);
    match axis {
        Axis::FaceAX => {
            front_normal = normal;
            front = dot(pos_a, front_normal) + h_a.x;
            side_normal = rot_a.col2;
            let side = dot(pos_a, side_normal);
            neg_side = -side + h_a.y;
            pos_side = side + h_a.y;
            neg_edge = EDGE3;
            pos_edge = EDGE1;
            compute_incident_edge(&mut incident, h_b, pos_b, rot_b, front_normal);
        }
        Axis::FaceAY => {
            front_normal = normal;
            front = dot(pos_a, front_normal) + h_a.y;
            side_normal = rot_a.col1;
            let side = dot(pos_a, side_normal);
            neg_side = -side + h_a.x;
            pos_side = side + h_a.x;
            neg_edge = EDGE2;
            pos_edge = EDGE4;
            compute_incident_edge(&mut incident, h_b, pos_b, rot_b, front_normal);
        }
        Axis::FaceBX => {
            front_normal = -normal;
            front = dot(pos_b, front_normal) + h_b.x;
            side_normal = rot_b.col2;
            let side = dot(pos_b, side_normal);
            neg_side = -side + h_b.y;
            pos_side = side + h_b.y;
            neg_edge = EDGE3;
            pos_edge = EDGE1;
            compute_incident_edge(&mut incident, h_a, pos_a, rot_a, front_normal);
        }
        Axis::FaceBY => {
            front_normal = -normal;
            front = dot(pos_b, front_normal) + h_b.y;
            side_normal = rot_b.col1;
            let side = dot(pos_b, side_normal);
            neg_side = -side + h_b.x;
            pos_side = side + h_b.x;
            neg_edge = EDGE2;
            pos_edge = EDGE4;
            compute_incident_edge(&mut incident, h_a, pos_a, rot_a, front_normal);
        }
    }

    let mut clip1 = [ClipVertex::default(); 2];
    let mut clip2 = [ClipVertex::default(); 2];
    if clip_segment_to_line(&mut clip1, &incident, -side_normal, neg_side, neg_edge) < 2 {
        return 0;
    }
    if clip_segment_to_line(&mut clip2, &clip1, side_normal, pos_side, pos_edge) < 2 {
        return 0;
    }

    let mut num = 0;
    for cp in &clip2 {
        let sep = dot(front_normal, cp.v) - front;
        if sep <= 0.0 {
            let ct = &mut contacts[num];
            ct.separation = sep;
            ct.normal = normal;
            ct.position = cp.v - sep * front_normal;
            ct.feature = cp.fp;
            if axis == Axis::FaceBX || axis == Axis::FaceBY {
                ct.feature.flip();
            }
            num += 1;
        }
    }
    num
}

fn geom(b: &Body) -> BoxGeom {
    BoxGeom { position: b.position, rotation: b.rotation, width: b.width }
}

/// Como `collide`, pero entiende `Body::shapes` (cuerpos compuestos): cada caja
/// se prueba por separado y los contactos se juntan; el índice de la caja va en
/// el «feature» para que el warm starting funcione. Si hay más de MAX_POINTS se
/// quedan los más hundidos.
fn collide_compound(out: &mut [Contact; MAX_POINTS], body1: &Body, body2: &Body) -> usize {
    if body1.shapes.is_empty() && body2.shapes.is_empty() {
        let mut c = [Contact::default(); 2];
        let n = collide(&mut c, &geom(body1), &geom(body2));
        out[..n].copy_from_slice(&c[..n]);
        return n;
    }
    let first_is_compound = !body1.shapes.is_empty();
    let (comp, other) = if first_is_compound { (body1, body2) } else { (body2, body1) };
    let r = Mat22::rot(comp.rotation);
    let other_g = geom(other);

    let mut all = [Contact::default(); 64];
    let mut n = 0;
    for (i, s) in comp.shapes.iter().enumerate() {
        if n >= 62 {
            break;
        }
        let proxy = BoxGeom { position: comp.position + r.mv(s.offset), rotation: comp.rotation, width: s.width };
        let mut c = [Contact::default(); 2];
        let k = if first_is_compound { collide(&mut c, &proxy, &other_g) } else { collide(&mut c, &other_g, &proxy) };
        for cj in c.iter_mut().take(k) {
            cj.feature.in_edge1 |= ((i as u8).wrapping_add(1)) << 4;
            all[n] = *cj;
            n += 1;
        }
    }
    if n > MAX_POINTS {
        all[..n].sort_unstable_by(|a, b| a.separation.total_cmp(&b.separation));
        n = MAX_POINTS;
    }
    out[..n].copy_from_slice(&all[..n]);
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caja_cae_y_se_queda_en_el_suelo() {
        let mut w = World::new(Vec2::new(0.0, 10.0), 10);
        let mut ground = Body::new(Vec2::new(100.0, 20.0), f32::MAX);
        ground.position = Vec2::new(0.0, 10.0 + 0.5); // tapa de arriba en y = 0.5
        w.add(ground);
        let mut b = Body::new(Vec2::new(1.0, 1.0), 1.0);
        b.position = Vec2::new(0.0, -3.0);
        b.shapes.push(Shape { offset: Vec2::new(0.0, 0.0), width: Vec2::new(1.0, 1.0) });
        let i = w.add(b);
        for _ in 0..600 {
            w.step(1.0 / 120.0);
        }
        let b = &w.bodies[i];
        assert!((b.position.y - 0.0).abs() < 0.05, "y = {}", b.position.y);
        assert!(b.velocity.length() < 0.05);
    }

    #[test]
    fn pin_la_deja_colgando() {
        let mut w = World::new(Vec2::new(0.0, 10.0), 10);
        let mut pivot = Body::new(Vec2::new(0.01, 0.01), f32::MAX);
        pivot.no_collide = true;
        let p = w.add(pivot);
        let mut b = Body::new(Vec2::new(1.0, 2.0), 1.0);
        b.position = Vec2::new(0.0, 0.5);
        let i = w.add(b);
        w.add_joint(p, i, Vec2::new(0.0, 0.0));
        for _ in 0..1200 {
            w.step(1.0 / 120.0);
        }
        // Cuelga del pivote: el centro queda a 0.5 debajo.
        let b = &w.bodies[i];
        assert!((b.position.y - 0.5).abs() < 0.05 && b.position.x.abs() < 0.05, "{:?}", b.position);
    }
}

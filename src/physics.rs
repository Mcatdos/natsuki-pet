//! Física de «lanzamiento» con box2d-lite (estilo Angry Birds): Natsuki es un
//! cuerpo compuesto que rebota, rueda y se voltea contra el suelo, el panel, las
//! paredes y el techo. Solo existe mientras va volando/rodando; luego se borra.
//! Todo entra y sale en píxeles de pantalla; por dentro trabaja en metros.

use crate::b2d::{Body, Shape, Vec2, World};
use crate::geom::{PointF, RectF};

const DT: f32 = 1.0 / 120.0; // paso fijo: igual a cualquier fps
const ITERATIONS: usize = 10;
const FRICTION: f32 = 0.6;
const BOUNCE: f32 = 0.35; // «rebota un poco»

#[derive(Clone, Copy, Debug)]
pub struct Impact {
    pub point: PointF,  // dónde chocó (px)
    pub normal: PointF, // hacia la pared/suelo (unitario)
    pub strength: f64,  // cambio de velocidad del golpe (px/s)
}

struct Sim {
    world: World,
    pet: usize,
    /// Pivote del ratón (cuerpo fijo que no choca) mientras la tienes agarrada.
    mouse: Option<usize>,
}

pub struct Physics {
    sim: Option<Sim>,
    target: PointF,
    mouse_pos: PointF,
    ppm: f64,
    acc: f64,
    /// Pose de un paso atrás: se dibuja entre esa y la actual (ver `lerp`).
    prev: (Vec2, f32),
    rest: f64,
    age: f64,
    // Impulso del paso anterior por pared y último golpe por pared. Vectores
    // chiquitos que se reutilizan (cero reservas de memoria por paso).
    prev_pn: Vec<(usize, f32)>,
    now_pn: Vec<(usize, f32)>,
    last_hit: Vec<(usize, f64)>,
    impacts: Vec<Impact>,
}

impl Physics {
    pub fn new() -> Self {
        Self {
            sim: None,
            target: PointF::default(),
            mouse_pos: PointF::default(),
            ppm: 100.0,
            acc: 0.0,
            prev: (Vec2::default(), 0.0),
            rest: 0.0,
            age: 0.0,
            prev_pn: Vec::new(),
            now_pn: Vec::new(),
            last_hit: Vec::new(),
            impacts: Vec::new(),
        }
    }

    /// statics: rectángulos fijos (suelo, paredes, techo) en px.
    /// shapes: cajas de la silueta, relativas al centro (px, sin rotar).
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &mut self,
        statics: &[RectF],
        shapes: &[RectF],
        center: PointF,
        box_w: f64,
        box_h: f64,
        vel: PointF,
        angle_deg: f64,
        spin_deg_per_sec: f64,
        ppm: f64,
        gravity_px: f64,
    ) {
        self.stop();
        self.ppm = ppm;
        let m = |v: f64| (v / ppm) as f32;
        let mut world = World::new(Vec2::new(0.0, m(gravity_px)), ITERATIONS);
        world.bodies.reserve(statics.len() + 2);
        for r in statics {
            let mut b = Body::new(Vec2::new(m(r.w), m(r.h)), f32::MAX);
            let c = r.center();
            b.position = Vec2::new(m(c.x), m(c.y));
            b.friction = FRICTION;
            b.restitution = BOUNCE;
            world.add(b);
        }
        let mut b = Body::new(Vec2::new(m(box_w), m(box_h)), 1.0);
        b.position = Vec2::new(m(center.x), m(center.y));
        b.rotation = angle_deg.to_radians() as f32;
        b.velocity = Vec2::new(m(vel.x), m(vel.y));
        b.angular_velocity = spin_deg_per_sec.to_radians() as f32;
        b.friction = FRICTION;
        b.restitution = BOUNCE;
        b.shapes = shapes
            .iter()
            .map(|r| {
                let c = r.center();
                Shape { offset: Vec2::new(m(c.x), m(c.y)), width: Vec2::new(m(r.w), m(r.h)) }
            })
            .collect();
        self.prev = (b.position, b.rotation);
        let pet = world.add(b);
        self.sim = Some(Sim { world, pet, mouse: None });
        self.acc = 0.0;
        self.rest = 0.0;
        self.age = 0.0;
        self.prev_pn.clear();
        self.last_hit.clear();
        self.impacts.clear();
    }

    /// Borra el mundo entero (cuerpos, contactos, unión del ratón).
    pub fn stop(&mut self) {
        self.sim = None;
        self.prev_pn.clear();
        self.now_pn.clear();
        self.last_hit.clear();
        // Que no se queden con capacidad de sobra entre lanzamientos.
        self.prev_pn.shrink_to(8);
        self.now_pn.shrink_to(8);
        self.last_hit.shrink_to(8);
        self.impacts.shrink_to(8);
    }

    pub fn held(&self) -> bool {
        self.sim.as_ref().is_some_and(|s| s.mouse.is_some())
    }
    pub fn set_target(&mut self, p: PointF) {
        self.target = p;
    }
    pub fn rest_time(&self) -> f64 {
        self.rest
    }
    pub fn age(&self) -> f64 {
        self.age
    }

    pub fn step(&mut self, dt: f64) {
        let ppm = self.ppm;
        let Some(sim) = self.sim.as_mut() else { return };
        self.acc += dt.min(0.05);
        self.age += dt;
        // El pivote (cursor) avanza parejo durante los sub-pasos de este cuadro.
        let steps = ((self.acc / DT as f64) as i32).min(8);
        let (from, to) = (self.mouse_pos, self.target);
        let held = sim.mouse.is_some();
        // (a 144 fps hay cuadros sin ningún paso: ahí el pivote todavía no avanza)
        let mouse_vel = if held && steps > 0 { (to - from) / (steps as f64 * DT as f64) } else { PointF::default() };
        let pet = sim.pet;
        let mut n = 0;
        while self.acc >= DT as f64 && n < 8 {
            n += 1;
            if let Some(mi) = sim.mouse {
                let p = from + (to - from) * (n as f64 / steps.max(1) as f64);
                let mb = &mut sim.world.bodies[mi];
                mb.position = Vec2::new((p.x / ppm) as f32, (p.y / ppm) as f32);
                mb.velocity = Vec2::new((mouse_vel.x / ppm) as f32, (mouse_vel.y / ppm) as f32);
                // Un poco de aire mientras cuelga, para que el columpio se vaya calmando.
                let pb = &mut sim.world.bodies[pet];
                pb.angular_velocity *= (-1.1 * DT).exp();
                pb.velocity *= (-0.35 * DT).exp();
            }
            let b = &sim.world.bodies[pet];
            self.prev = (b.position, b.rotation);
            sim.world.step(DT);
            self.acc -= DT as f64;

            // Golpes: el impulso normal de cada pared SUBE de golpe (el de solo estar
            // apoyada es chiquito y constante). La masa es 1, así que impulso = Δv.
            self.now_pn.clear();
            for a in sim.world.arbiters.values() {
                if a.body1 != pet && a.body2 != pet {
                    continue;
                }
                let wall = if a.body1 == pet { a.body2 } else { a.body1 };
                let sgn = if a.body1 == pet { 1.0f32 } else { -1.0 }; // normal: de body1 a body2
                let (mut sum, mut p, mut nrm) = (0.0f32, Vec2::default(), Vec2::default());
                for ct in &a.contacts[..a.num_contacts] {
                    sum += ct.pn;
                    p += ct.pn * ct.position;
                    nrm = ct.normal;
                }
                self.now_pn.push((wall, sum));
                let before = self.prev_pn.iter().find(|e| e.0 == wall).map_or(0.0, |e| e.1);
                if sum - before > 1.4 {
                    // más de ~1.4 m/s de golpe
                    let jump = (sum - before) as f64 * ppm;
                    let lh = self.last_hit.iter_mut().find(|e| e.0 == wall);
                    let fresh = lh.as_ref().is_none_or(|e| self.age - e.1 > 0.09);
                    if fresh {
                        match lh {
                            Some(e) => e.1 = self.age,
                            None => self.last_hit.push((wall, self.age)),
                        }
                        let at = (1.0 / sum) * p;
                        self.impacts.push(Impact {
                            point: PointF::new(at.x as f64 * ppm, at.y as f64 * ppm),
                            normal: PointF::new((sgn * nrm.x) as f64, (sgn * nrm.y) as f64),
                            strength: jump,
                        });
                    }
                }
            }
            std::mem::swap(&mut self.prev_pn, &mut self.now_pn);
        }
        if let Some(mi) = sim.mouse.filter(|_| n > 0) {
            self.mouse_pos = to;
            sim.world.bodies[mi].position = Vec2::new((to.x / ppm) as f32, (to.y / ppm) as f32);
        }
        let pb = &sim.world.bodies[pet];
        let v = pb.velocity.length();
        if !held && v < 0.25 && pb.angular_velocity.abs() < 0.6 {
            self.rest += dt;
        } else {
            self.rest = 0.0;
        }
    }

    /// Qué tan adelante va el cuadro dentro del paso actual (0..1). La física avanza
    /// en pasos fijos de 1/120 s y los cuadros no caen justo en ellos: sin esto,
    /// unos cuadros avanzaban 1 paso y otros 3 (o 0), y el vuelo se veía a tirones.
    fn lerp(&self) -> f32 {
        (self.acc / DT as f64).clamp(0.0, 1.0) as f32
    }

    pub fn center(&self) -> PointF {
        match &self.sim {
            Some(s) => {
                let (a, b) = (self.prev.0, s.world.bodies[s.pet].position);
                let p = a + self.lerp() * (b - a);
                PointF::new(p.x as f64 * self.ppm, p.y as f64 * self.ppm)
            }
            None => PointF::default(),
        }
    }

    pub fn angle_deg(&self) -> f64 {
        self.sim.as_ref().map_or(0.0, |s| {
            let (a, b) = (self.prev.1, s.world.bodies[s.pet].rotation);
            ((a + self.lerp() * (b - a)) as f64).to_degrees()
        })
    }

    /// Golpes desde la última llamada (se vacía).
    pub fn take_impacts(&mut self, out: &mut Vec<Impact>) {
        out.clear();
        out.append(&mut self.impacts);
    }

    /// Agarrarla: un pin (Joint) entre el cursor y el punto exacto donde le picaste.
    pub fn grab(&mut self, cursor: PointF, random_sign: f32) {
        if self.sim.is_none() {
            return;
        }
        if self.held() {
            self.release(1e9);
        }
        let ppm = self.ppm;
        let sim = self.sim.as_mut().unwrap();
        let mut mb = Body::new(Vec2::new(0.01, 0.01), f32::MAX); // fijo: lo mueve el ratón
        mb.no_collide = true;
        mb.position = Vec2::new((cursor.x / ppm) as f32, (cursor.y / ppm) as f32);
        let anchor = mb.position;
        let mi = sim.world.add(mb);
        let j = sim.world.add_joint(mi, sim.pet, anchor);
        sim.world.joints[j].bias_factor = 0.35; // sigue al cursor sin retraso
        sim.mouse = Some(mi);
        self.target = cursor;
        self.mouse_pos = cursor;
        self.rest = 0.0;
        // Empujoncito mínimo: si la agarras justo de abajo no se queda «parada» en
        // equilibrio perfecto sobre el cursor.
        sim.world.bodies[sim.pet].angular_velocity += 0.25 * random_sign;
    }

    pub fn release(&mut self, max_speed_px: f64) {
        let ppm = self.ppm;
        let Some(sim) = self.sim.as_mut() else { return };
        let Some(mi) = sim.mouse.take() else { return };
        // El pivote es el último cuerpo y la única unión: se quitan sin dejar huecos.
        sim.world.joints.clear();
        debug_assert_eq!(mi, sim.world.bodies.len() - 1);
        sim.world.bodies.truncate(mi);
        sim.world.arbiters.retain(|k, _| k.0 != mi && k.1 != mi);
        // Que no salga disparada a la luna si la azotas muy fuerte.
        let max_v = (max_speed_px / ppm) as f32;
        let pb = &mut sim.world.bodies[sim.pet];
        let v = pb.velocity.length();
        if v > max_v {
            pb.velocity *= max_v / v;
        }
        pb.angular_velocity = pb.angular_velocity.clamp(-25.0, 25.0);
        self.rest = 0.0;
        self.age = 0.0; // el «tiempo de vuelo» cuenta desde que la sueltas
        self.last_hit.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cualquier fps, y con cuadros que no llegan parejos, el vuelo avanza lo que
    /// toca en cada cuadro (la 3.0 daba tirones de hasta 50 %, y a 144 fps se
    /// congelaba en uno de cada seis cuadros).
    #[test]
    fn vuelo_sin_tirones() {
        for (fps, jitter) in [(60.0, 0.0006), (75.0, 0.0006), (144.0, 0.0004)] {
            let mut ph = Physics::new();
            let body = [RectF::new(-50.0, -80.0, 100.0, 160.0)];
            ph.start(&[], &body, PointF::default(), 100.0, 160.0, PointF::new(1000.0, 0.0), 0.0, 0.0, 100.0, 2600.0);
            let mut rng = crate::geom::Rng::seeded();
            let mut last = 0.0;
            for i in 0..600 {
                let dt = 1.0 / fps + rng.f(-jitter, jitter);
                ph.step(dt);
                let v = (ph.center().x - last) / dt;
                last = ph.center().x;
                assert!(i < 5 || (v - 1000.0).abs() < 20.0, "{fps} fps, cuadro {i}: {v} px/s");
            }
        }
    }
}

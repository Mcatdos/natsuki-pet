//! Tipos de geometría chiquitos (con la misma semántica que QPoint/QRect de Qt,
//! para que el comportamiento portado de la 2.9 sea idéntico).

use std::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub, SubAssign};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointF {
    pub x: f64,
    pub y: f64,
}

impl PointF {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
    pub fn len(self) -> f64 {
        self.x.hypot(self.y)
    }
    pub fn manhattan(self) -> f64 {
        self.x.abs() + self.y.abs()
    }
}
impl Add for PointF {
    type Output = PointF;
    fn add(self, o: PointF) -> PointF {
        PointF::new(self.x + o.x, self.y + o.y)
    }
}
impl Sub for PointF {
    type Output = PointF;
    fn sub(self, o: PointF) -> PointF {
        PointF::new(self.x - o.x, self.y - o.y)
    }
}
impl Neg for PointF {
    type Output = PointF;
    fn neg(self) -> PointF {
        PointF::new(-self.x, -self.y)
    }
}
impl Mul<f64> for PointF {
    type Output = PointF;
    fn mul(self, a: f64) -> PointF {
        PointF::new(self.x * a, self.y * a)
    }
}
impl Div<f64> for PointF {
    type Output = PointF;
    fn div(self, a: f64) -> PointF {
        PointF::new(self.x / a, self.y / a)
    }
}
impl AddAssign for PointF {
    fn add_assign(&mut self, o: PointF) {
        self.x += o.x;
        self.y += o.y;
    }
}
impl SubAssign for PointF {
    fn sub_assign(&mut self, o: PointF) {
        self.x -= o.x;
        self.y -= o.y;
    }
}
impl MulAssign<f64> for PointF {
    fn mul_assign(&mut self, a: f64) {
        self.x *= a;
        self.y *= a;
    }
}

/// Rectángulo entero estilo QRect: right() = x + w - 1, bottom() = y + h - 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    /// Desde las esquinas (incluidas), como QRect(QPoint, QPoint).
    pub fn from_corners(l: i32, t: i32, r: i32, b: i32) -> Self {
        Self { x: l, y: t, w: r - l + 1, h: b - t + 1 }
    }
    pub fn left(&self) -> i32 {
        self.x
    }
    pub fn top(&self) -> i32 {
        self.y
    }
    pub fn right(&self) -> i32 {
        self.x + self.w - 1
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h - 1
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn center_y(&self) -> i32 {
        (self.top() + self.bottom()) / 2
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }
    pub fn contains_rect(&self, o: &Rect) -> bool {
        !o.is_empty() && o.x >= self.x && o.y >= self.y && o.right() <= self.right() && o.bottom() <= self.bottom()
    }
    pub fn intersected(&self, o: &Rect) -> Rect {
        let l = self.x.max(o.x);
        let t = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        if r < l || b < t {
            Rect::default()
        } else {
            Rect::from_corners(l, t, r, b)
        }
    }
    pub fn united(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        Rect::from_corners(
            self.x.min(o.x),
            self.y.min(o.y),
            self.right().max(o.right()),
            self.bottom().max(o.bottom()),
        )
    }
    pub fn adjusted(&self, dl: i32, dt: i32, dr: i32, db: i32) -> Rect {
        Rect::from_corners(self.x + dl, self.y + dt, self.right() + dr, self.bottom() + db)
    }
    pub fn area(&self) -> f64 {
        if self.is_empty() {
            0.0
        } else {
            self.w as f64 * self.h as f64
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl RectF {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn from_points(a: PointF, b: PointF) -> Self {
        Self::new(a.x, a.y, b.x - a.x, b.y - a.y)
    }
    pub fn center(&self) -> PointF {
        PointF::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
    pub fn united(&self, o: &RectF) -> RectF {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        let l = self.x.min(o.x);
        let t = self.y.min(o.y);
        let r = (self.x + self.w).max(o.x + o.w);
        let b = (self.y + self.h).max(o.y + o.h);
        RectF::new(l, t, r - l, b - t)
    }
    pub fn contains_rect(&self, o: &RectF) -> bool {
        o.x >= self.x && o.y >= self.y && o.x + o.w <= self.x + self.w && o.y + o.h <= self.y + self.h
    }
    /// QRectF::toAlignedRect: el rectángulo entero más chico que lo cubre.
    pub fn to_aligned(&self) -> Rect {
        let l = self.x.floor() as i32;
        let t = self.y.floor() as i32;
        let r = (self.x + self.w).ceil() as i32;
        let b = (self.y + self.h).ceil() as i32;
        Rect::new(l, t, r - l, b - t)
    }
}

/// Generador pseudoaleatorio chiquito (xorshift64*): no hace falta más para
/// decidir si brinca o baila.
pub struct Rng(u64);

impl Rng {
    pub fn seeded() -> Self {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        Rng((t ^ ((std::process::id() as u64) << 32)) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// [a, b)
    pub fn f(&mut self, a: f64, b: f64) -> f64 {
        let u = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        a + u * (b - a)
    }
    /// [a, b] (ambos incluidos)
    pub fn i(&mut self, a: i32, b: i32) -> i32 {
        a + (self.next() % ((b - a + 1) as u64)) as i32
    }
}

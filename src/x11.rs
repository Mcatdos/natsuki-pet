//! Todo lo de X11 (por XWayland en Plasma Wayland, igual que la 2.9 con Qt):
//! ventanas ARGB sin marco, recorte con SHAPE, monitores con RandR, cursores.

use crate::geom::Rect;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

x11rb::atom_manager! {
    pub Atoms: AtomsCookie {
        _NET_WM_STATE,
        _NET_WM_STATE_SKIP_TASKBAR,
        _NET_WM_STATE_SKIP_PAGER,
        _NET_WM_STATE_ABOVE,
        _KDE_NET_WM_SKIP_CLOSE_ANIMATION,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_WINDOW_TYPE_UTILITY,
        _NET_WM_WINDOW_TYPE_POPUP_MENU,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WORKAREA,
        _NET_WM_CM_S0,
        UTF8_STRING,
        _NATSUKI_FRAME,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Monitor {
    pub geom: Rect,
    pub avail: Rect,
    pub primary: bool,
}

/// Pantallas tal como las ve X (XWayland). `avail` = geometría disponible (como
/// QScreen::availableGeometry: con un solo monitor, recortada a _NET_WORKAREA).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Screens {
    pub list: Vec<Monitor>,
}

impl Screens {
    pub fn at(&self, x: i32, y: i32) -> Option<usize> {
        self.list.iter().position(|m| m.geom.contains(x, y))
    }
    pub fn primary(&self) -> Monitor {
        *self.list.iter().find(|m| m.primary).or(self.list.first()).expect("al menos una pantalla")
    }
    /// Unión de todas las pantallas (QScreen::virtualGeometry).
    pub fn virtual_geom(&self) -> Rect {
        self.list.iter().fold(Rect::default(), |acc, m| acc.united(&m.geom))
    }
    /// La pantalla en (x, y), o la más cercana si el punto queda fuera de todas.
    pub fn nearest(&self, x: i32, y: i32) -> Monitor {
        if let Some(i) = self.at(x, y) {
            return self.list[i];
        }
        let mut best: Option<(i64, Monitor)> = None;
        for m in &self.list {
            let g = m.geom;
            let dx = if x < g.left() { g.left() - x } else if x > g.right() { x - g.right() } else { 0 } as i64;
            let dy = if y < g.top() { g.top() - y } else if y > g.bottom() { y - g.bottom() } else { 0 } as i64;
            let d = dx * dx + dy * dy;
            if best.as_ref().is_none_or(|b| d < b.0) {
                best = Some((d, *m));
            }
        }
        best.map(|b| b.1).unwrap_or_else(|| self.primary())
    }
}

pub struct X {
    pub conn: RustConnection,
    pub root: Window,
    pub atoms: Atoms,
    pub visual: Visualid,
    pub colormap: Colormap,
    pub depth: u8,
    has_shape: bool,
    /// Hay compositor (KWin en Wayland siempre). Sin él, lo transparente se vería
    /// negro y entonces sí hay que recortar lo visible.
    pub composited: bool,
    pub has_randr: bool,
    /// Factor de escala de XWayland/Xft (Xft.dpi / 96), como devicePixelRatio de Qt.
    pub dpr: f64,
    pub cursor_hand: Cursor,
    pub cursor_grab: Cursor,
    pub cursor_arrow: Cursor,
    max_put_bytes: usize,
    /// Cuadros mandados que X todavía no atiende.
    pending: u32,
    /// Búfer para juntar las filas de un pedazo (se reutiliza entre cuadros; se
    /// suelta con `release_scratch` cuando ya nada se mueve).
    scratch: Vec<u32>,
}

impl X {
    pub fn connect() -> Res<X> {
        let (conn, screen_num) = x11rb::connect(None)?;
        let screen = conn.setup().roots[screen_num].clone();
        let root = screen.root;
        let atoms = Atoms::new(&conn)?.reply()?;

        // Visual de 32 bits (ARGB) para que lo transparente se vea transparente.
        let mut found = None;
        for d in &screen.allowed_depths {
            if d.depth != 32 {
                continue;
            }
            if let Some(v) = d.visuals.iter().find(|v| v.class == VisualClass::TRUE_COLOR) {
                found = Some(v.visual_id);
                break;
            }
        }
        let visual = found.ok_or("el servidor X no tiene visual ARGB de 32 bits")?;
        let colormap = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, colormap, root, visual)?;

        let has_shape = conn.extension_information(shape::X11_EXTENSION_NAME)?.is_some();
        let has_randr = conn.extension_information(randr::X11_EXTENSION_NAME)?.is_some()
            && conn.randr_query_version(1, 5)?.reply().is_ok_and(|v| v.major_version > 1 || v.minor_version >= 5);
        if has_randr {
            conn.randr_select_input(
                root,
                randr::NotifyMask::SCREEN_CHANGE | randr::NotifyMask::CRTC_CHANGE | randr::NotifyMask::OUTPUT_CHANGE,
            )?;
        }
        // Cambios de _NET_WORKAREA (el área libre de paneles).
        conn.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE))?;

        let db = x11rb::resource_manager::new_from_default(&conn)?;
        let dpi: Option<f64> = db.get_value("Xft.dpi", "").ok().flatten();
        let dpr = dpi.filter(|d| *d >= 48.0 && *d <= 480.0).map_or(1.0, |d| d / 96.0);

        let handle = x11rb::cursor::Handle::new(&conn, screen_num, &db)?.reply()?;
        let load = |names: &[&str]| -> Res<Cursor> {
            for n in names {
                if let Ok(c) = handle.load_cursor(&conn, n) {
                    if c != x11rb::NONE {
                        return Ok(c);
                    }
                }
            }
            Ok(x11rb::NONE)
        };
        let cursor_hand = load(&["pointer", "hand2", "pointing_hand"])?;
        let cursor_grab = load(&["grabbing", "closedhand", "dnd-move", "fleur"])?;
        let cursor_arrow = load(&["default", "left_ptr"])?;
        drop(handle);
        drop(db);

        // Cuánto cabe en un PutImage (con BIG-REQUESTS si el servidor lo tiene).
        let composited = conn.get_selection_owner(atoms._NET_WM_CM_S0)?.reply().is_ok_and(|r| r.owner != x11rb::NONE);

        let max_put_bytes = conn.maximum_request_bytes().saturating_sub(64).max(16 * 1024);

        Ok(X {
            conn,
            root,
            atoms,
            visual,
            colormap,
            depth: 32,
            has_shape,
            composited,
            has_randr,
            dpr,
            cursor_hand,
            cursor_grab,
            cursor_arrow,
            max_put_bytes,
            pending: 0,
            scratch: Vec::new(),
        })
    }

    /// Ventana sin marco, ARGB y «override-redirect» (como Qt::X11BypassWindowManagerHint):
    /// el escritorio no la acomoda, la pone en la capa de arriba y nosotros la movemos.
    pub fn create_window(&self, w: u16, h: u16, events: EventMask, title: &str, popup: bool) -> Res<Window> {
        let win = self.conn.generate_id()?;
        self.conn.create_window(
            self.depth,
            win,
            self.root,
            -20000,
            -20000,
            w,
            h,
            0,
            WindowClass::INPUT_OUTPUT,
            self.visual,
            &CreateWindowAux::new()
                .background_pixel(0)
                .border_pixel(0)
                .colormap(self.colormap)
                .override_redirect(1)
                .save_under(0)
                .event_mask(events),
        )?;
        let a = &self.atoms;
        // WM_NAME es Latin-1 (la «ú» de «menú» cabe); _NET_WM_NAME es UTF-8.
        let latin1: Vec<u8> = title.chars().map(|c| if (c as u32) < 256 { c as u8 } else { b'?' }).collect();
        self.conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, &latin1)?;
        self.conn.change_property8(PropMode::REPLACE, win, a._NET_WM_NAME, a.UTF8_STRING, title.as_bytes())?;
        self.conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"natsuki-pet\0natsuki-pet\0")?;
        self.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_PID, AtomEnum::CARDINAL, &[std::process::id()])?;
        // Que el escritorio no la cuente como «tarea» (barra, paginador, alt+tab).
        self.conn.change_property32(
            PropMode::REPLACE,
            win,
            a._NET_WM_STATE,
            AtomEnum::ATOM,
            &[a._NET_WM_STATE_SKIP_TASKBAR, a._NET_WM_STATE_SKIP_PAGER, a._NET_WM_STATE_ABOVE],
        )?;
        let ty = if popup { a._NET_WM_WINDOW_TYPE_POPUP_MENU } else { a._NET_WM_WINDOW_TYPE_UTILITY };
        self.conn.change_property32(PropMode::REPLACE, win, a._NET_WM_WINDOW_TYPE, AtomEnum::ATOM, &[ty])?;
        self.conn.change_property32(PropMode::REPLACE, win, a._KDE_NET_WM_SKIP_CLOSE_ANIMATION, AtomEnum::CARDINAL, &[1])?;
        Ok(win)
    }

    pub fn create_gc(&self, win: Window) -> Res<Gcontext> {
        let gc = self.conn.generate_id()?;
        self.conn.create_gc(gc, win, &CreateGCAux::new().graphics_exposures(0))?;
        Ok(gc)
    }

    pub fn set_cursor(&self, win: Window, c: Cursor) {
        let _ = self.conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().cursor(c));
    }

    pub fn move_window(&self, win: Window, x: i32, y: i32) {
        let _ = self.conn.configure_window(win, &ConfigureWindowAux::new().x(x).y(y));
    }

    #[cfg(test)]
    pub fn set_composited(&mut self, on: bool) {
        self.composited = on;
    }

    /// Qué parte de la ventana recibe clics (lo de fuera pasa a la ventana de atrás).
    ///
    /// Con compositor se usa SOLO la forma de ENTRADA: Xwayland se la pasa a KWin y
    /// el dibujo no se toca. Hasta la 3.0 se recortaba lo VISIBLE (BOUNDING), y cada
    /// vez que ese recorte crece el servidor X borra la ventana entera: Natsuki
    /// parpadeaba al empezar cada movimiento. Sin compositor no queda de otra, pero
    /// entonces hay que llamar a esto ANTES de dibujar.
    pub fn set_hit_shape(&self, win: Window, rects: &[Rectangle]) {
        if !self.has_shape {
            return;
        }
        let kind = if self.composited { shape::SK::INPUT } else { shape::SK::BOUNDING };
        let _ = self.conn.shape_rectangles(shape::SO::SET, kind, ClipOrdering::UNSORTED, win, 0, 0, rects);
    }

    /// Que la ventana no reciba el ratón (Qt::WindowTransparentForInput).
    pub fn set_input_transparent(&self, win: Window) {
        if self.has_shape {
            let _ = self.conn.shape_rectangles(shape::SO::SET, shape::SK::INPUT, ClipOrdering::UNSORTED, win, 0, 0, &[]);
        }
    }

    /// Sube un pedazo (`r`) de una imagen a la ventana. La imagen ya viene en el
    /// formato de X (ARGB32 premultiplicado; en memoria B G R A), así que no hay
    /// nada que convertir: solo copiar filas, o ni eso si `r` abarca todo el ancho.
    pub fn put(&mut self, win: Window, gc: Gcontext, img: &[u32], img_w: i32, r: Rect) {
        let r = r.intersected(&Rect::new(0, 0, img_w, img.len() as i32 / img_w.max(1)));
        if r.is_empty() {
            return;
        }
        let (x0, w, stride) = (r.x as usize, r.w as usize, img_w as usize);
        let rows_per = (self.max_put_bytes / (w * 4)).clamp(1, r.h as usize);
        let mut y = r.y as usize;
        let end = (r.y + r.h) as usize;
        while y < end {
            let n = rows_per.min(end - y);
            let rows = &img[y * stride..(y + n) * stride];
            let px: &[u32] = if w == stride {
                rows
            } else {
                self.scratch.clear();
                self.scratch.reserve_exact(n * w);
                for row in rows.chunks_exact(stride) {
                    self.scratch.extend_from_slice(&row[x0..x0 + w]);
                }
                &self.scratch
            };
            let (pw, ph) = (r.w as u16, n as u16);
            let _ = self.conn.put_image(ImageFormat::Z_PIXMAP, win, gc, pw, ph, r.x as i16, y as i16, 0, self.depth, as_bytes(px));
            y += n;
        }
    }

    /// Como `put` con todo el ancho, para una imagen que ya viene en bytes (el menú).
    pub fn put_bytes(&self, win: Window, gc: Gcontext, img: &[u8], img_w: i32, r: Rect) {
        let row = img_w as usize * 4;
        let rows_per = (self.max_put_bytes / row).max(1);
        for (i, part) in img[..row * r.h as usize].chunks(row * rows_per).enumerate() {
            let (w, h, y) = (img_w as u16, (part.len() / row) as u16, (i * rows_per) as i16);
            let _ = self.conn.put_image(ImageFormat::Z_PIXMAP, win, gc, w, h, 0, y, 0, self.depth, part);
        }
    }

    /// Suelta el búfer de `put` (al quedarse todo quieto).
    pub fn release_scratch(&mut self) {
        self.scratch = Vec::new();
    }

    /// Lee las pantallas (RandR 1.5 «monitores»; si no hay, la raíz entera).
    pub fn read_screens(&self) -> Screens {
        let mut list = Vec::new();
        if self.has_randr {
            if let Ok(Ok(rep)) = self.conn.randr_get_monitors(self.root, true).map(|c| c.reply()) {
                for m in rep.monitors {
                    if m.width == 0 || m.height == 0 {
                        continue;
                    }
                    let g = Rect::new(m.x as i32, m.y as i32, m.width as i32, m.height as i32);
                    list.push(Monitor { geom: g, avail: g, primary: m.primary });
                }
            }
        }
        if list.is_empty() {
            let (w, h) = self
                .conn
                .get_geometry(self.root)
                .ok()
                .and_then(|c| c.reply().ok())
                .map_or((1920, 1080), |g| (g.width as i32, g.height as i32));
            let g = Rect::new(0, 0, w, h);
            list.push(Monitor { geom: g, avail: g, primary: true });
        }
        // Qt: con UN monitor usa _NET_WORKAREA; con varios, la geometría completa.
        if list.len() == 1 {
            if let Some(wa) = self.work_area() {
                let a = list[0].geom.intersected(&wa);
                if !a.is_empty() {
                    list[0].avail = a;
                }
            }
        }
        Screens { list }
    }

    fn work_area(&self) -> Option<Rect> {
        let rep = self
            .conn
            .get_property(false, self.root, self.atoms._NET_WORKAREA, AtomEnum::CARDINAL, 0, 4)
            .ok()?
            .reply()
            .ok()?;
        let v: Vec<u32> = rep.value32()?.collect();
        if v.len() < 4 || v[2] == 0 || v[3] == 0 {
            return None;
        }
        Some(Rect::new(v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32))
    }

    /// Marca el final de un cuadro: X nos devuelve este aviso cuando ya lo atendió.
    pub fn frame_sent(&mut self, win: Window) {
        let ev = ClientMessageEvent::new(32, win, self.atoms._NATSUKI_FRAME, [0u32; 5]);
        if self.conn.send_event(false, win, EventMask::NO_EVENT, ev).is_ok() {
            self.pending += 1;
        }
    }
    pub fn frame_done(&mut self) {
        self.pending = self.pending.saturating_sub(1);
    }
    /// X va atrasado (CPU o GPU a tope): mandarle más cuadros solo los amontona y
    /// luego salen todos de golpe. Mejor saltarse este.
    pub fn behind(&self) -> bool {
        self.pending >= 2
    }

    pub fn flush(&self) {
        let _ = self.conn.flush();
    }
}

/// Los mismos pixeles vistos como bytes.
fn as_bytes(p: &[u32]) -> &[u8] {
    // SAFETY: todo u32 son 4 bytes válidos y u8 no pide alineación.
    unsafe { std::slice::from_raw_parts(p.as_ptr().cast(), std::mem::size_of_val(p)) }
}

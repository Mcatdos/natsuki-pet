//! Le pregunta a KWin dónde están las barras de tareas (paneles) para que
//! Natsuki se pare ENCIMA del panel.
//!
//! Igual que la 2.9: el script de KWin se carga UNA sola vez, con nombre fijo
//! «natsuki_pet», y se queda vivo: él avisa por D-Bus (kwinReply) solo cuando
//! cambian las pantallas o se agrega/quita/mueve un panel. Al salir se descarga;
//! al arrancar se limpian restos de otras sesiones (incluidos los de la 2.8).

use crate::geom::{PointF, Rect, RectF};
use crate::json::{self, Json};
use crate::x11::Screens;
use dbus::blocking::Connection;
use dbus::channel::Sender;
use dbus::Message;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PLUGIN: &str = "natsuki_pet"; // nombre FIJO del script en KWin

/// Script de KWin que se queda vivo. Solo manda algo cuando el resultado cambia
/// (las animaciones de un panel que se esconde no inundan el D-Bus).
const SCRIPT: &str = r#"
(function () {
  const TOK = %TOK%;
  let last = "";
  function report() {
    try {
      let g = workspace.virtualScreenGeometry;
      if (!g || !(g.width > 0)) {
        g = {x: 0, y: 0, width: 0, height: 0};
        const scr = workspace.screens || [];
        for (let i = 0; i < scr.length; ++i) {
          const s = scr[i].geometry;
          g.width = Math.max(g.width, s.x + s.width); g.height = Math.max(g.height, s.y + s.height);
        }
      }
      const ps = [];
      const wins = workspace.windowList ? workspace.windowList() : workspace.clientList();
      for (const w of wins) {
        if (!w.dock) continue;
        const f = w.frameGeometry;
        ps.push({x: f.x, y: f.y, w: f.width, h: f.height});
      }
      const json = JSON.stringify({tok: TOK, vx: g.x, vy: g.y, vw: g.width, vh: g.height, panels: ps});
      if (json === last) return;
      last = json;
      callDBus("org.natsuki.Pet", "/Pet", "org.natsuki.Pet", "kwinReply", json);
    } catch (e) {}
  }
  function watch(w) {
    if (!w || !w.dock) return false;
    try { w.frameGeometryChanged.connect(report); } catch (e) {}
    return true;
  }
  try {
    const wins = workspace.windowList ? workspace.windowList() : workspace.clientList();
    for (const w of wins) watch(w);
  } catch (e) {}
  const added = workspace.windowAdded || workspace.clientAdded;
  const removed = workspace.windowRemoved || workspace.clientRemoved;
  if (added) added.connect(function (w) { if (watch(w)) report(); });
  if (removed) removed.connect(function (w) { if (w && w.dock) report(); });
  if (workspace.screensChanged) workspace.screensChanged.connect(report);
  if (workspace.virtualScreenGeometryChanged) workspace.virtualScreenGeometryChanged.connect(report);
  report();
})();
"#;

fn kwin_msg(method: &str) -> Message {
    Message::new_method_call("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", method).expect("nombres D-Bus válidos")
}

pub fn kwin_up(conn: &Connection) -> bool {
    let p = conn.with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", Duration::from_millis(1000));
    p.method_call::<(bool,), _, _, _>("org.freedesktop.DBus", "NameHasOwner", ("org.kde.KWin",))
        .map(|r| r.0)
        .unwrap_or(false)
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

fn unload(conn: &Connection, name: &str, timeout_ms: u64) -> bool {
    let p = conn.with_proxy("org.kde.KWin", "/Scripting", Duration::from_millis(timeout_ms));
    p.method_call::<(bool,), _, _, _>("org.kde.kwin.Scripting", "unloadScript", (name,))
        .map(|r| r.0)
        .unwrap_or(false)
}

pub struct Panels {
    enabled: bool,
    file: PathBuf,
    last: Option<Json>,
    loaded: bool,
    got_reply: bool,
    tried_start: bool,
    load_tries: u32,
    debounce_at: Option<Instant>,
    run_check_at: Option<Instant>,
    load_at: Option<Instant>,
    pid: u32,
}

impl Panels {
    pub fn new() -> Panels {
        Panels {
            enabled: std::env::var_os("NATSUKI_SIN_PANELES").is_none(),
            file: runtime_dir().join("natsuki-kwin-pet.js"),
            last: None,
            loaded: false,
            got_reply: false,
            tried_start: false,
            load_tries: 0,
            debounce_at: None,
            run_check_at: None,
            load_at: None,
            pid: std::process::id(),
        }
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        [self.debounce_at, self.run_check_at, self.load_at].into_iter().flatten().min()
    }

    /// Limpia restos, carga el script.
    pub fn start(&mut self, conn: &Connection) {
        if !self.enabled || !kwin_up(conn) {
            return;
        }
        self.cleanup_leftovers(conn);
        self.load(conn);
    }

    /// KWin cambió de dueño en el bus (se reinició o apenas arrancó).
    pub fn kwin_owner_changed(&mut self, new_owner: &str) {
        if !self.enabled {
            return;
        }
        self.loaded = false;
        self.got_reply = false;
        self.tried_start = false;
        self.load_tries = 0;
        self.run_check_at = None;
        self.load_at = if new_owner.is_empty() { None } else { Some(Instant::now() + Duration::from_millis(1500)) };
    }

    /// Restos de otras sesiones de Natsuki (mientras KWin siga siendo el mismo):
    ///  • «natsuki_pet» si la anterior se cerró de golpe (kill -9, crash);
    ///  • los «natsuki_<pid>_<n>» de la 2.8 que no alcanzaron a descargarse
    ///    (se reconocen por sus archivos natsuki-kwin-<pid>-<n>.js).
    fn cleanup_leftovers(&mut self, conn: &Connection) {
        unload(conn, PLUGIN, 500);
        let dir = runtime_dir();
        let mut max_req: Vec<(u64, u32)> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let Some(rest) = name.strip_prefix("natsuki-kwin-").and_then(|r| r.strip_suffix(".js")) else { continue };
                if let Some((pid, n)) = rest.split_once('-') {
                    if let (Ok(pid), Ok(n)) = (pid.parse::<u64>(), n.parse::<u32>()) {
                        match max_req.iter_mut().find(|e| e.0 == pid) {
                            Some(e) => e.1 = e.1.max(n),
                            None => max_req.push((pid, n)),
                        }
                    }
                }
                let _ = std::fs::remove_file(e.path());
            }
        }
        let (mut calls, mut freed) = (0, 0);
        'outer: for (pid, max) in max_req {
            for n in 1..=max {
                if calls >= 3000 {
                    break 'outer;
                }
                calls += 1;
                if unload(conn, &format!("natsuki_{pid}_{n}"), 500) {
                    freed += 1;
                }
            }
        }
        if freed > 0 {
            eprintln!("natsuki-pet: descargué {freed} script(s) viejos de KWin");
        }
    }

    fn load(&mut self, conn: &Connection) {
        if self.loaded || !kwin_up(conn) {
            return;
        }
        let js = SCRIPT.replace("%TOK%", &self.pid.to_string());
        if std::fs::write(&self.file, js).is_err() {
            return;
        }
        let file = self.file.to_string_lossy().into_owned();
        let p = conn.with_proxy("org.kde.KWin", "/Scripting", Duration::from_millis(2000));
        let id = p
            .method_call::<(i32,), _, _, _>("org.kde.kwin.Scripting", "loadScript", (file.as_str(), PLUGIN))
            .map(|r| r.0)
            .unwrap_or(-2);
        if id < 0 {
            // -1: aún existe uno con ese nombre (KWin lo borra un instante después
            // de unloadScript). Reintentar un poco más tarde.
            self.load_tries += 1;
            if id == -1 && self.load_tries <= 5 {
                unload(conn, PLUGIN, 500);
                self.load_at = Some(Instant::now() + Duration::from_millis(400));
            } else {
                let _ = std::fs::remove_file(&self.file);
            }
            return;
        }
        self.loaded = true;
        // Arrancar SOLO nuestro script (/Scripting/Script<id>.run), no Scripting.start().
        if let Ok(m) = Message::new_method_call("org.kde.KWin", format!("/Scripting/Script{id}"), "org.kde.kwin.Script", "run") {
            let _ = conn.send(m);
        }
        self.run_check_at = Some(Instant::now() + Duration::from_millis(3000));
    }

    /// Devuelve true si hay que volver a aplicar los paneles.
    pub fn tick(&mut self, now: Instant, conn: &Connection) -> bool {
        if self.load_at.is_some_and(|t| t <= now) {
            self.load_at = None;
            if self.load_tries == 0 && kwin_up(conn) {
                // KWin acaba de (re)aparecer
                self.cleanup_leftovers(conn);
            }
            self.load(conn);
        }
        if self.run_check_at.is_some_and(|t| t <= now) {
            self.run_check_at = None;
            // No contestó: el script no arrancó con run(). Plan B, UNA sola vez:
            // Scripting.start() (lo que hacía la 2.8 en cada refresco).
            if !self.got_reply && self.loaded && !self.tried_start {
                self.tried_start = true;
                let _ = conn.send(kwin_msg("start"));
            }
        }
        if self.debounce_at.is_some_and(|t| t <= now) {
            self.debounce_at = None;
            return true;
        }
        false
    }

    pub fn shutdown(&mut self, conn: &Connection) {
        self.debounce_at = None;
        self.run_check_at = None;
        self.load_at = None;
        if self.loaded && kwin_up(conn) {
            unload(conn, PLUGIN, 1000);
        }
        self.loaded = false;
        let _ = std::fs::remove_file(&self.file);
    }

    /// Llegó un mensaje del script. Devuelve true si hay que aplicar YA.
    pub fn kwin_reply(&mut self, text: &str) -> bool {
        let Some(o) = json::parse(text) else { return false };
        if o.num("tok") as u64 != self.pid as u64 {
            return false; // de otra Natsuki
        }
        self.last = Some(o);
        if !self.got_reply {
            // primera respuesta: ya corre; el .js ya no hace falta
            self.got_reply = true;
            self.run_check_at = None;
            let _ = std::fs::remove_file(&self.file);
            return true;
        }
        // varias seguidas (mover un panel) → una sola
        self.debounce_at = Some(Instant::now() + Duration::from_millis(250));
        false
    }

    pub fn has_data(&self) -> bool {
        self.last.is_some()
    }

    /// Convierte lo último que dijo KWin (px lógicos de Wayland) a px de X.
    pub fn rects(&self, scr: &Screens) -> Vec<Rect> {
        let Some(o) = &self.last else { return Vec::new() };
        let (vx, vy, vw, vh) = (o.num("vx"), o.num("vy"), o.num("vw"), o.num("vh"));
        let ours = scr.virtual_geom();
        // Proporcional: funciona aunque haya escalado (125 %, 150 %…) en XWayland.
        let map = |x: f64, y: f64| {
            if vw <= 0.0 || vh <= 0.0 {
                return PointF::new(x, y);
            }
            PointF::new(
                ours.x as f64 + (x - vx) * ours.w as f64 / vw,
                ours.y as f64 + (y - vy) * ours.h as f64 / vh,
            )
        };
        o.arr("panels")
            .iter()
            .map(|p| {
                let (x, y) = (p.num("x"), p.num("y"));
                let a = map(x, y);
                let b = map(x + p.num("w"), y + p.num("h"));
                RectF::from_points(a, b).to_aligned()
            })
            .collect()
    }
}

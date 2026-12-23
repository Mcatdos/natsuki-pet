//! Natsuki Pet — mascota de escritorio ligera para KDE Plasma (CachyOS).
//! Versión 3: reescrita en Rust (sin Qt). Un solo hilo, sin recolector y sin
//! reservar memoria en cada cuadro (salvo los contactos de la física).
//!
//!   natsuki-pet                  arranca (si ya está corriendo, hace una pirueta)
//!   Opciones: --scale 0.8  --fps 60  --calm
//!   NATSUKI_DEBUG=1              cada 10 s: recortes, golpes con polvo y RAM
//!   NATSUKI_SIN_PANELES=1        (diagnóstico) no cargar el script de KWin
//!   NATSUKI_SIN_POLVO=1          (diagnóstico) sin la ventana del polvo

mod b2d;
mod dust;
mod geom;
mod json;
mod menu;
mod panels;
mod pet;
mod physics;
mod x11;

use dbus::blocking::Connection as Bus;
use dbus::channel::{MatchingReceiver, Sender};
use dbus::message::{MatchRule, MessageType};
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const BUS_NAME: &str = "org.natsuki.Pet";

const INTROSPECT: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.natsuki.Pet">
    <method name="kwinReply"><arg name="json" type="s" direction="in"/></method>
    <method name="pirouette"/>
  </interface>
</node>"#;

/// Lo que llega por D-Bus (se atiende en el bucle principal).
enum Cmd {
    KwinReply(String),
    Pirouette,
    KwinOwner(String),
}

// --- Memoria -------------------------------------------------------------------

/// Devuelve a Linux la memoria libre que glibc se queda guardada.
fn trim_memory() {
    unsafe {
        libc::malloc_trim(0);
    }
}

fn rss_kib() -> u64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    let pages: u64 = s.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
    pages * (unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64) / 1024
}

// --- Señales → salida limpia (truco del «self-pipe») ----------------------------

static SIG_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(_: libc::c_int) {
    let fd = SIG_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let b = 1u8;
        unsafe {
            libc::write(fd, &b as *const u8 as *const libc::c_void, 1);
        }
    }
}

/// SIGTERM / SIGINT / SIGHUP → salir por el bucle (así se alcanza a descargar el
/// script de KWin aunque nos cierren con pkill).
fn quit_on_signals() -> Option<RawFd> {
    let mut fds = [0; 2];
    unsafe {
        if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) != 0 {
            return None;
        }
        SIG_FD.store(fds[1], Ordering::Relaxed);
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaction(s, &sa, std::ptr::null_mut());
        }
    }
    Some(fds[0])
}

// --- Fluidez con la compu cargada ---------------------------------------------------

/// Se acabó el tiempo de CPU seguido que permite el tiempo real: algo se trabó.
extern "C" fn on_cpu_hog(_: libc::c_int) {
    unsafe {
        let p: libc::sched_param = std::mem::zeroed();
        libc::sched_setscheduler(0, libc::SCHED_OTHER, &p);
    }
}

/// Que un render o un juego no la dejen esperando turno: usa ~1 ms de CPU por cuadro,
/// pero lo necesita a tiempo. Pide tiempo real con la prioridad más baja (como KWin);
/// si el sistema no lo permite, el «nice» más alto que se pueda. Los programas que
/// lance (Konsole, la compilación al actualizar) NO lo heredan.
/// Seguro: si llegara a ocupar 0.2 s de CPU sin parar, vuelve a prioridad normal.
fn raise_priority() {
    unsafe {
        libc::prctl(libc::PR_SET_TIMERSLACK, 1 as libc::c_ulong); // despertar en punto (normal: hasta 50 µs tarde)
        let mut lim: libc::rlimit = std::mem::zeroed();
        libc::getrlimit(libc::RLIMIT_RTTIME, &mut lim);
        lim.rlim_cur = lim.rlim_max.min(200_000);
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_cpu_hog as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        let p = libc::sched_param { sched_priority: 1 };
        if libc::sigaction(libc::SIGXCPU, &sa, std::ptr::null_mut()) == 0
            && libc::setrlimit(libc::RLIMIT_RTTIME, &lim) == 0
            && libc::sched_setscheduler(0, libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, &p) == 0
        {
            return;
        }
        let normal = libc::sched_param { sched_priority: 0 };
        libc::sched_setscheduler(0, libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK, &normal);
        let now = libc::getpriority(libc::PRIO_PROCESS, 0);
        for n in -11..now {
            if libc::setpriority(libc::PRIO_PROCESS, 0, n) == 0 {
                return;
            }
        }
    }
}

// --- Programas externos ------------------------------------------------------------

fn has_program(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// Lanza un programa desacoplado (setsid -f: no queda como hijo nuestro, ni zombi).
fn spawn(program: &str, args: &[&str]) -> bool {
    use std::process::{Command, Stdio};
    Command::new("setsid")
        .arg("-f")
        .arg(program)
        .args(args)
        .current_dir(std::env::var_os("HOME").unwrap_or_else(|| "/".into()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn downloads_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
    let cfg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    if let Ok(s) = std::fs::read_to_string(cfg.join("user-dirs.dirs")) {
        for line in s.lines() {
            if let Some(v) = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=") {
                let v = v.trim_matches('"').replace("$HOME", &home.to_string_lossy());
                let p = PathBuf::from(v);
                if p.is_dir() {
                    return p;
                }
            }
        }
    }
    for d in ["Descargas", "Downloads"] {
        if home.join(d).is_dir() {
            return home.join(d);
        }
    }
    home
}

fn newest_zip(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("natsuki-pet") && n.ends_with(".zip") && e.path().is_file()
        })
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
        .map(|e| e.path())
}

fn notify(msg: &str) {
    if has_program("notify-send") {
        spawn("notify-send", &["-a", "Natsuki", "-i", "natsuki-pet", "Natsuki", msg]);
    }
}

/// «Actualizar desde GitHub» / «Actualizar (zip en Descargas)»: abre Konsole y
/// corre actualizar.sh, que compara versiones e instala con instalar.sh --auto.
fn self_update(from_github: bool) {
    let zip = if from_github { None } else { newest_zip(&downloads_dir()) };
    if !from_github && zip.is_none() {
        return notify("Pon el zip nuevo (natsuki-pet….zip) en Descargas y vuelve a intentarlo.");
    }
    if !has_program("konsole") {
        return notify("Necesito Konsole para actualizarme.");
    }
    let source = if from_github { "github" } else { "zip" };
    let zip = zip.unwrap_or_default();
    let script = include_str!("actualizar.sh");
    spawn("konsole", &["-e", "bash", "-c", script, "natsuki-update", source, &zip.to_string_lossy(), VERSION]);
}

// --- D-Bus -----------------------------------------------------------------------------

/// Registra el nombre en el bus. Si ya hay una Natsuki, le pide una pirueta y
/// devuelve None (esta se cierra).
fn setup_bus(tx: mpsc::Sender<Cmd>) -> Result<Option<Bus>, dbus::Error> {
    use dbus::blocking::stdintf::org_freedesktop_dbus::RequestNameReply;
    // Canal con «watch» activado: así el bucle principal puede esperar en su fd.
    let mut ch = dbus::channel::Channel::get_private(dbus::channel::BusType::Session)?;
    ch.set_watch_enabled(true);
    let bus = Bus::from(ch);
    let r = bus.request_name(BUS_NAME, false, false, true)?;
    if r != RequestNameReply::PrimaryOwner {
        let p = bus.with_proxy(BUS_NAME, "/Pet", Duration::from_millis(2000));
        let _: Result<(), _> = p.method_call(BUS_NAME, "pirouette", ());
        return Ok(None);
    }
    let _ = bus.add_match_no_cb(
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.kde.KWin'",
    );
    bus.start_receive(
        MatchRule::new(),
        Box::new(move |msg, conn| {
            match msg.msg_type() {
                MessageType::MethodCall => {
                    let member = msg.member().map(|m| m.to_string()).unwrap_or_default();
                    let iface = msg.interface().map(|m| m.to_string()).unwrap_or_default();
                    let path = msg.path().map(|m| m.to_string()).unwrap_or_default();
                    let reply = match (iface.as_str(), member.as_str()) {
                        ("org.natsuki.Pet" | "", "kwinReply") if path == "/Pet" => {
                            if let Ok(s) = msg.read1::<&str>() {
                                let _ = tx.send(Cmd::KwinReply(s.to_string()));
                            }
                            Some(msg.method_return())
                        }
                        ("org.natsuki.Pet" | "", "pirouette") if path == "/Pet" => {
                            let _ = tx.send(Cmd::Pirouette);
                            Some(msg.method_return())
                        }
                        ("org.freedesktop.DBus.Introspectable", "Introspect") => {
                            let xml = if path == "/Pet" { INTROSPECT } else { "<node><node name=\"Pet\"/></node>" };
                            Some(msg.method_return().append1(xml))
                        }
                        ("org.freedesktop.DBus.Peer", "Ping") => Some(msg.method_return()),
                        _ => {
                            let name = dbus::strings::ErrorName::new("org.freedesktop.DBus.Error.UnknownMethod").unwrap();
                            let text = std::ffi::CString::new("método desconocido").unwrap();
                            Some(msg.error(&name, &text))
                        }
                    };
                    if let Some(r) = reply {
                        if !msg.get_no_reply() {
                            let _ = conn.send(r);
                        }
                    }
                }
                MessageType::Signal => {
                    if msg.member().as_deref() == Some("NameOwnerChanged") {
                        if let Ok((name, _old, new)) = msg.read3::<&str, &str, &str>() {
                            if name == "org.kde.KWin" {
                                let _ = tx.send(Cmd::KwinOwner(new.to_string()));
                            }
                        }
                    }
                }
                _ => {}
            }
            true
        }),
    );
    Ok(Some(bus))
}

// --- La app ---------------------------------------------------------------------------------

struct App {
    x: x11::X,
    scr: x11::Screens,
    rng: geom::Rng,
    pet: pet::Pet,
    dust: Option<dust::Dust>,
    menu: menu::Menu,
    panels: panels::Panels,
    bus: Option<Bus>,
    rx: mpsc::Receiver<Cmd>,
    quit: bool,
    debug: bool,
    // Temporizadores sueltos
    panels_start_at: Option<Instant>,
    screens_at: Option<Instant>,
    remap_at: Option<Instant>,
    trim_at: Option<Instant>,
    debug_at: Option<Instant>,
}

impl App {
    fn next_deadline(&self) -> Option<Instant> {
        [
            self.pet.next_deadline(),
            // Mientras Natsuki se mueve, el polvo va en sus mismos cuadros.
            self.dust.as_ref().filter(|_| !self.pet.animating()).and_then(|d| d.next_deadline()),
            self.menu.next_deadline(),
            self.bus.as_ref().and_then(|_| self.panels.next_deadline()),
            self.panels_start_at,
            self.screens_at,
            self.remap_at,
            self.trim_at,
            self.debug_at,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn apply_panels(&mut self) {
        if !self.panels.has_data() {
            return;
        }
        let r = self.panels.rects(&self.scr);
        self.pet.set_panels(r, &mut self.x, &self.scr);
    }

    /// Después de cada cosa que pasa: atender lo que Natsuki le pidió al resto.
    fn after(&mut self) {
        if !self.pet.dust_out.is_empty() {
            let k = self.pet.phys_scale();
            for d in std::mem::take(&mut self.pet.dust_out) {
                if let Some(dust) = self.dust.as_mut() {
                    dust.spawn(&mut self.x, &mut self.rng, d.at, d.normal, d.strength, k);
                }
            }
        }
        if let Some(at) = self.pet.menu_at.take() {
            let paused = self.pet.paused;
            if let Err(e) = self.menu.show(&mut self.x, &self.scr, at, paused, VERSION) {
                eprintln!("natsuki-pet: no pude abrir el menú: {e}");
            }
        }
        let mut trim = std::mem::take(&mut self.pet.want_trim);
        trim |= std::mem::take(&mut self.menu.want_trim);
        if let Some(d) = self.dust.as_mut() {
            trim |= std::mem::take(&mut d.want_trim);
        }
        if trim {
            // un ratito después, cuando ya se soltó todo
            let t = Instant::now() + Duration::from_millis(500);
            self.trim_at = Some(self.trim_at.map_or(t, |o| o.min(t)));
        }
    }

    fn menu_action(&mut self, a: menu::Action) {
        use menu::Action::*;
        match a {
            Pirouette => self.pet.pirouette(&self.scr),
            Jump => self.pet.jump(&self.scr),
            Dance => self.pet.dance(&self.scr),
            TogglePause => {
                let p = !self.pet.paused;
                self.pet.set_paused(p);
            }
            UpdateGithub => self_update(true),
            UpdateZip => self_update(false),
            Quit => self.quit = true,
        }
    }

    fn handle_x(&mut self, ev: Event) {
        let menu_win = self.menu.window();
        let pet_win = self.pet.win;
        match ev {
            Event::ButtonPress(e) if Some(e.event) == menu_win && self.menu.open => {
                if let Some(a) = self.menu.button(&mut self.x, true, e.event_x, e.event_y) {
                    self.menu_action(a);
                }
            }
            Event::ButtonRelease(e) if Some(e.event) == menu_win && self.menu.open => {
                if let Some(a) = self.menu.button(&mut self.x, false, e.event_x, e.event_y) {
                    self.menu_action(a);
                }
            }
            Event::MotionNotify(e) if Some(e.event) == menu_win && self.menu.open => {
                self.menu.motion(&mut self.x, e.event_x, e.event_y);
            }
            Event::KeyPress(e) if self.menu.open => {
                if let Some(a) = self.menu.key(&mut self.x, e.detail) {
                    self.menu_action(a);
                }
            }
            Event::ButtonPress(e) if e.event == pet_win => {
                self.pet.button_press(
                    &mut self.x,
                    &self.scr,
                    &mut self.rng,
                    e.detail,
                    (e.event_x, e.event_y),
                    (e.root_x, e.root_y),
                    e.time,
                );
            }
            Event::ButtonRelease(e) if e.event == pet_win => {
                self.pet.button_release(&mut self.x, &self.scr, e.detail);
            }
            Event::MotionNotify(e) if e.event == pet_win => self.pet.motion((e.root_x, e.root_y)),
            Event::Expose(e) => {
                let r = geom::Rect::new(e.x as i32, e.y as i32, e.width as i32, e.height as i32);
                if e.window == pet_win {
                    self.pet.expose(&mut self.x, r);
                } else if Some(e.window) == menu_win {
                    if e.count == 0 {
                        self.menu.expose(&mut self.x);
                    }
                } else if let Some(d) = self.dust.as_mut() {
                    d.expose(&mut self.x, e.window);
                }
            }
            Event::ClientMessage(e) if e.type_ == self.x.atoms._NATSUKI_FRAME => self.x.frame_done(),
            Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => self.screens_soon(),
            Event::PropertyNotify(e) if e.window == self.x.root && e.atom == self.x.atoms._NET_WORKAREA => self.screens_soon(),
            Event::Error(e) if self.debug => eprintln!("natsuki-pet: error de X: {e:?}"),
            _ => {}
        }
        self.after();
    }

    fn screens_soon(&mut self) {
        self.screens_at = Some(Instant::now() + Duration::from_millis(300));
    }

    fn handle_cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Pirouette => self.pet.pirouette(&self.scr),
            Cmd::KwinReply(s) => {
                if self.panels.kwin_reply(&s) {
                    self.apply_panels();
                }
            }
            Cmd::KwinOwner(new) => self.panels.kwin_owner_changed(&new),
        }
        self.after();
    }

    fn timers(&mut self, now: Instant) {
        let mut drew = self.pet.tick(now, &mut self.x, &self.scr, &mut self.rng);
        if let Some(d) = self.dust.as_mut() {
            drew |= d.tick(now, &mut self.x, drew);
        }
        if drew {
            self.x.frame_sent(self.pet.win);
        }
        self.after();
        self.menu.tick(now, &mut self.x);
        if let Some(bus) = self.bus.as_ref() {
            if self.panels_start_at.is_some_and(|t| t <= now) {
                self.panels_start_at = None;
                self.panels.start(bus);
            }
            if self.panels.tick(now, bus) {
                self.apply_panels();
            }
        }
        if self.screens_at.is_some_and(|t| t <= now) {
            self.screens_at = None;
            let scr = self.x.read_screens();
            // RandR y _NET_WORKAREA avisan aunque nada haya cambiado de tamaño.
            if scr != self.scr {
                self.scr = scr;
                self.pet.screens_changed(&self.scr);
            }
            self.apply_panels();
            // Por si KWin todavía no avisa de la geometría nueva: otra vez en 2 s.
            self.remap_at = Some(now + Duration::from_secs(2));
        }
        if self.remap_at.is_some_and(|t| t <= now) {
            self.remap_at = None;
            self.apply_panels();
        }
        if self.trim_at.is_some_and(|t| t <= now) {
            self.trim_at = None;
            if !self.pet.animating() && !self.dust.as_ref().is_some_and(|d| d.active()) {
                self.x.release_scratch();
                trim_memory();
            }
        }
        if self.debug_at.is_some_and(|t| t <= now) {
            self.debug_at = Some(now + Duration::from_secs(10));
            let bursts = self.dust.as_mut().map_or(0, |d| std::mem::take(&mut d.burst_count));
            eprintln!(
                "natsuki-pet: últimos 10 s → recortes: {} · golpes con polvo: {} · RAM: {} KiB",
                std::mem::take(&mut self.pet.mask_sets),
                bursts,
                rss_kib()
            );
        }
        self.after();
    }
}

/// Se cayó el D-Bus de la sesión: seguir sin él (sin paneles), sin quedarse
/// girando sobre un descriptor muerto.
fn drop_bus(app: &mut App, fd: &mut Option<RawFd>) {
    if app.bus.take().is_some() {
        eprintln!("natsuki-pet: se perdió la conexión con D-Bus; sigo sin paneles");
    }
    *fd = None;
}

fn usage() {
    println!(
        "natsuki-pet {VERSION}\n\nOpciones:\n  --scale N   tamaño (0.3 a 3; 1 = normal)\n  --fps N     cuadros por segundo (15 a 144; 60 = normal)\n  --calm      se mueve la mitad de seguido\n  --version   muestra la versión"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (mut scale, mut calm, mut fps) = (1.0f64, 1.0f64, 60i32);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--version" => {
                println!("{VERSION}");
                return;
            }
            "-h" | "--help" => {
                usage();
                return;
            }
            "--scale" if i + 1 < args.len() => {
                i += 1;
                scale = args[i].parse::<f64>().unwrap_or(1.0).clamp(0.3, 3.0);
            }
            "--fps" if i + 1 < args.len() => {
                i += 1;
                fps = args[i].parse().unwrap_or(60);
            }
            "--calm" => calm = 2.0,
            _ => {}
        }
        i += 1;
    }

    // No reservar una arena de malloc por hilo (las bibliotecas pueden crear alguno).
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }

    // Una sola Natsuki: si ya hay una corriendo, le pedimos una pirueta y salimos.
    let (tx, rx) = mpsc::channel();
    let bus = match setup_bus(tx) {
        Ok(Some(b)) => Some(b),
        Ok(None) => return,
        Err(e) => {
            eprintln!("natsuki-pet: sin D-Bus ({e}); sigo sin paneles ni instancia única");
            None
        }
    };

    let mut x = match x11::X::connect() {
        Ok(x) => x,
        Err(e) => {
            eprintln!("natsuki-pet: no pude conectarme a X/XWayland: {e}");
            std::process::exit(1);
        }
    };
    let scr = x.read_screens();
    let mut rng = geom::Rng::seeded();
    let pet = match pet::Pet::new(&mut x, &scr, &mut rng, scale, fps, calm) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("natsuki-pet: {e}");
            std::process::exit(1);
        }
    };
    // Las ventanas del polvo: se crean aquí, después de Natsuki (para quedar
    // delante de ella), y se reutilizan en cada golpe. Sin compositor no hay polvo: su ventana
    // transparente se vería como un cuadro negro.
    let dust = if x.composited && std::env::var_os("NATSUKI_SIN_POLVO").is_none() {
        dust::Dust::new(&mut x, pet.phys_scale(), pet.frame_interval()).map_err(|e| eprintln!("natsuki-pet: sin polvo: {e}")).ok()
    } else {
        None
    };
    x.flush();

    let sig_fd = quit_on_signals();
    raise_priority();
    let debug = std::env::var_os("NATSUKI_DEBUG").is_some();
    let now = Instant::now();
    let mut app = App {
        x,
        scr,
        rng,
        pet,
        dust,
        menu: menu::Menu::new(),
        panels: panels::Panels::new(),
        bus,
        rx,
        quit: false,
        debug,
        // Barras de tareas: el script de KWin se carga una vez y avisa solo
        // cuando cambian pantallas o paneles.
        panels_start_at: Some(now + Duration::from_millis(600)),
        screens_at: None,
        remap_at: None,
        trim_at: Some(now + Duration::from_secs(4)), // ya cargó todo: suelta lo que sobró
        debug_at: debug.then(|| now + Duration::from_secs(10)),
    };

    let x_fd = app.x.conn.stream().as_raw_fd();
    let mut bus_fd = app.bus.as_ref().map(|b| b.channel().watch().fd);

    'main: loop {
        let mut busy = false;
        // 1) Eventos de X ya recibidos.
        loop {
            match app.x.conn.poll_for_event() {
                Ok(Some(ev)) => {
                    busy = true;
                    app.handle_x(ev);
                }
                Ok(None) => break,
                Err(e) => {
                    eprintln!("natsuki-pet: se perdió la conexión con X: {e}");
                    break 'main;
                }
            }
        }
        // 2) Mensajes de D-Bus.
        let mut bus_lost = false;
        if let Some(bus) = app.bus.as_ref() {
            loop {
                match bus.process(Duration::ZERO) {
                    Ok(true) => busy = true,
                    Ok(false) => break,
                    Err(_) => {
                        bus_lost = true;
                        break;
                    }
                }
            }
        }
        if bus_lost {
            drop_bus(&mut app, &mut bus_fd);
        }
        while let Ok(c) = app.rx.try_recv() {
            busy = true;
            app.handle_cmd(c);
        }
        // 3) Temporizadores.
        let now = Instant::now();
        if app.next_deadline().is_some_and(|t| t <= now) {
            busy = true;
            app.timers(now);
        }
        if app.quit {
            break;
        }
        if app.x.conn.flush().is_err() {
            break;
        }
        if let Some(bus) = app.bus.as_ref() {
            bus.channel().flush();
        }
        if busy {
            continue; // volver a revisar antes de dormir
        }

        // 4) Dormir hasta que pase algo (0 % de CPU si está quieta).
        let mut fds = [
            libc::pollfd { fd: x_fd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: bus_fd.unwrap_or(-1), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: sig_fd.unwrap_or(-1), events: libc::POLLIN, revents: 0 },
        ];
        let ts = app.next_deadline().map(|t| {
            let d = t.saturating_duration_since(Instant::now());
            libc::timespec { tv_sec: d.as_secs() as libc::time_t, tv_nsec: d.subsec_nanos() as libc::c_long }
        });
        let tsp = ts.as_ref().map_or(std::ptr::null(), |t| t as *const libc::timespec);
        let r = unsafe { libc::ppoll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, tsp, std::ptr::null()) };
        if r > 0 && fds[2].revents != 0 {
            break; // SIGTERM / SIGINT / SIGHUP
        }
        if r > 0 && fds[1].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            drop_bus(&mut app, &mut bus_fd);
        }
        if r > 0 && fds[0].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            eprintln!("natsuki-pet: X cerró la conexión");
            break;
        }
    }

    // Al salir (menú «Salir», pkill, cerrar sesión): descargar el script de KWin.
    app.menu.close(&mut app.x);
    if let Some(bus) = app.bus.as_ref() {
        app.panels.shutdown(bus);
        let _ = bus.release_name(BUS_NAME);
    }
    app.x.flush();
}

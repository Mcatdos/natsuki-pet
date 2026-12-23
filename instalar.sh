#!/usr/bin/env bash
# Instala o ACTUALIZA Natsuki Pet en CachyOS / Arch.
#   ./instalar.sh          instalación normal (pregunta autoarranque y limpieza)
#   ./instalar.sh --auto   sin preguntas (lo usa Natsuki con «Actualizar»)
set -e
AUTO=0; [[ "$1" == "--auto" ]] && AUTO=1
cd "$(dirname "$(readlink -f "$0")")"
SRC="$PWD"
VER=$(grep -m1 '^pkgver=' PKGBUILD | cut -d= -f2)
AUTOSTART="$HOME/.config/autostart/natsuki-pet.desktop"

pink() { printf '\e[1;35m%s\e[0m\n' "$*"; }
ask()  { [[ $AUTO == 1 ]] && return 1; read -rp "$1 [s/N] " r; [[ $r =~ ^[sS]$ ]]; }

[[ $EUID -eq 0 ]] && { echo "Córrelo sin sudo; te pedirá la contraseña cuando haga falta."; exit 1; }
command -v pacman >/dev/null || { echo "Este instalador es para CachyOS / Arch."; exit 1; }

pink "== Natsuki Pet $VER =="
OLD=$(pacman -Q natsuki-pet 2>/dev/null | awk '{print $2}' || true)
[[ -n "$OLD" ]] && echo "Instalada: $OLD  →  actualizando a $VER-1"

pink ">> Dependencias…"
PKGS=(base-devel pkgconf dbus fontconfig unzip)
# Rust: si ya tienes cargo (paquete rust o rustup) se usa ese; si no, se instala rust.
command -v cargo >/dev/null || PKGS+=(rust)
sudo pacman -S --needed --noconfirm "${PKGS[@]}"

pink ">> Compilando (la primera vez baja las bibliotecas de Rust; tarda un minuto)…"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
mkdir "$WORK/natsuki"
cp -r "$SRC"/. "$WORK/natsuki/"
rm -rf "$WORK/natsuki/target" "$WORK/natsuki/src/target" "$WORK/natsuki/pkg"
( cd "$WORK/natsuki" && makepkg -sfi --noconfirm )

# Restos de versiones viejas
rm -f "$HOME/.local/bin/natsuki-pet" "$HOME/.local/share/applications/natsuki-pet.desktop"
[[ -f "$AUTOSTART" ]] && cp /usr/share/applications/natsuki-pet.desktop "$AUTOSTART"

# La voz y la IA de la 2.4 ya no se usan: ofrecer borrarlas (ocupan bastante disco).
DATA="$HOME/.local/share/natsuki-pet"
if [[ -d "$DATA" ]]; then
  SZ=$(du -sh "$DATA" 2>/dev/null | cut -f1)
  if ask "Esta versión ya no usa voz ni IA. ¿Borrar sus archivos ($SZ en $DATA)?"; then
    rm -rf "$DATA" "$HOME/.config/natsuki-pet"
    echo "Borrado."
  fi
fi

if [[ ! -f "$AUTOSTART" ]] && ask "¿Que Natsuki arranque sola al iniciar sesión?"; then
  mkdir -p "$(dirname "$AUTOSTART")"
  cp /usr/share/applications/natsuki-pet.desktop "$AUTOSTART"
fi

# Cerrar la que esté corriendo. Con SIGTERM descarga su script de KWin antes de
# salir; esperamos a que de verdad se cierre (si no, la nueva vería a la vieja
# todavía registrada en D-Bus y solo le pediría una pirueta).
pkill -x natsuki-pet 2>/dev/null || true
pkill -f 'natsuki-pet/voice.py' 2>/dev/null || true
for _ in $(seq 30); do pgrep -x natsuki-pet >/dev/null || break; sleep 0.1; done
pkill -9 -x natsuki-pet 2>/dev/null || true

# plasmashell no devuelve sola la memoria que ya acumuló con versiones viejas.
if ask "¿Reiniciar plasmashell ahora para soltar esa memoria? (el panel parpadea unos segundos)"; then
  if systemctl --user is-active -q plasma-plasmashell.service 2>/dev/null; then
    systemctl --user restart plasma-plasmashell.service
  else
    (kquitapp6 plasmashell 2>/dev/null || pkill -x plasmashell) && sleep 1
    setsid -f plasmashell >/dev/null 2>&1 </dev/null
  fi
  sleep 3
fi
cd "$HOME"
setsid -f natsuki-pet >/dev/null 2>&1 </dev/null

pink "¡Listo! Natsuki $VER está corriendo."
cat <<'TXT'
  • Arrástrala y suéltala con fuerza para lanzarla
  • Clic = saltito · Doble clic = pirueta
  • Clic derecho = menú (pirueta, salta, bailar, quedarse quieta)
  • Desinstalar: sudo pacman -R natsuki-pet
TXT

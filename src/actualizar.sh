# Lo corre Natsuki dentro de Konsole (va incluido en el programa).
#   $1 = github | zip      $2 = ruta del zip      $3 = versión instalada
set -u
FUENTE=$1 ZIP=$2 TENGO=$3
REPO=https://github.com/Mcatdos/natsuki-pet

T=$(mktemp -d) || exit 1
# Pase lo que pase, la ventana espera una tecla: así se alcanza a leer el error.
fin() { rm -rf "$T"; echo; read -n1 -rsp 'Presiona una tecla para cerrar…' _; echo; }
trap fin EXIT
falla() { printf '\e[1;31m%s\e[0m\n' "$*"; exit 1; }

if [[ $FUENTE == github ]]; then
  echo "Buscando la última versión en $REPO …"
  curl -fsSL --proto '=https' --connect-timeout 15 --retry 2 -o "$T/n.tar.gz" "$REPO/archive/refs/heads/main.tar.gz" \
    || falla "No pude descargarla. Revisa tu internet e inténtalo de nuevo."
  tar -xzf "$T/n.tar.gz" -C "$T" || falla "La descarga llegó dañada. Inténtalo de nuevo."
else
  echo "Usando $ZIP"
  unzip -q "$ZIP" -d "$T" || falla "No pude abrir ese zip."
fi

DIR=$(dirname "$(find "$T" -name instalar.sh -type f | head -n1)")
[[ -f $DIR/instalar.sh && -f $DIR/PKGBUILD ]] || falla "Ahí no viene Natsuki Pet (falta instalar.sh o PKGBUILD)."
NUEVA=$(sed -n 's/^pkgver=\([0-9][0-9.]*\)$/\1/p' "$DIR/PKGBUILD" | head -n1)
[[ -n $NUEVA ]] || falla "No pude leer la versión nueva."

echo "Tienes la $TENGO; ahí está la $NUEVA."
if [[ $NUEVA == "$TENGO" || $(printf '%s\n' "$NUEVA" "$TENGO" | sort -V | tail -n1) == "$TENGO" ]]; then
  if [[ $FUENTE == github ]]; then
    echo "Ya tienes la última versión."
    exit 0
  fi
  read -rp "Ese zip no es más nuevo. ¿Instalarlo de todos modos? [s/N] " r
  [[ $r =~ ^[sS]$ ]] || exit 0
fi

cd "$DIR" && bash ./instalar.sh --auto || falla "No se pudo instalar; el error está arriba. Sigues con la $TENGO."

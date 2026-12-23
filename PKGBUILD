# Paquete local de Natsuki Pet (lo usa instalar.sh; también sirve: makepkg -si)
pkgname=natsuki-pet
pkgver=3.3.1
pkgrel=1
pkgdesc="Natsuki (DDLC): mascota de escritorio ligera para KDE Plasma (Rust)"
arch=('x86_64')
url="https://github.com/Mcatdos/natsuki-pet"
license=('custom')
depends=('dbus' 'gcc-libs' 'glibc' 'xorg-xwayland' 'fontconfig')
makedepends=('cargo' 'pkgconf')
optdepends=('konsole: actualizarse desde el zip en Descargas'
            'curl: actualizarse desde GitHub'
            'unzip: actualizarse desde el zip en Descargas'
            'libnotify: avisos'
            'noto-fonts: letras del menú')
options=('!debug' '!lto')

prepare() {
  cd "$startdir"
  export RUSTUP_TOOLCHAIN=stable
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
  cd "$startdir"
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR="$srcdir/target"
  cargo build --frozen --release
}

check() {
  cd "$startdir"
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR="$srcdir/target"
  cargo test --frozen --release
}

package() {
  install -Dm755 "$srcdir/target/release/natsuki-pet" "$pkgdir/usr/bin/natsuki-pet"
  install -Dm644 "$startdir/natsuki-pet.desktop" "$pkgdir/usr/share/applications/natsuki-pet.desktop"
  install -Dm644 "$startdir/sprites/happy.png" "$pkgdir/usr/share/pixmaps/natsuki-pet.png"
  install -Dm644 "$startdir/LICENSE-box2d-lite" "$pkgdir/usr/share/licenses/$pkgname/LICENSE-box2d-lite"
}

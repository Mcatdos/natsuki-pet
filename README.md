# Natsuki Pet

Mascota de escritorio ligera de Natsuki (*Doki Doki Literature Club!*) para KDE Plasma 6 en CachyOS / Arch. Está escrita en Rust: ~5.5 MB de RAM y 0 % de CPU cuando está quieta.

- Camina a saltitos, brinca, baila y hace piruetas sola.
- Agárrala de donde le piques, columpiala y aviéntala: rebota con física (box2d-lite) y suelta polvito.
- Se para encima de la barra de tareas y cruza entre monitores.
- Solo cuenta si le picas a ella: en lo transparente, el clic pasa a la ventana de atrás.

## Instalar

```
git clone https://github.com/Mcatdos/natsuki-pet
cd natsuki-pet
bash instalar.sh
```

Para actualizar: clic derecho en Natsuki y **Actualizar desde GitHub**, o **Actualizar (zip en Descargas)** si ya tienes el zip.

Opciones: `--scale 0.8`, `--fps 30`, `--calm`. El resto (uso, cambios, diagnóstico) está en [LEEME.txt](LEEME.txt).

## Programar

```
cargo build --release
cargo test --release
```

## Créditos

- Física: box2d-lite de Erin Catto (MIT), portada a Rust. Ver [LICENSE-box2d-lite](LICENSE-box2d-lite).
- Natsuki y su arte son de Team Salvato. Este es un proyecto de fans, sin relación con Team Salvato.

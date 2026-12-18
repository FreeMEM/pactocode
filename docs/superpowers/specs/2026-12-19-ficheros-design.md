# Ficheros: explorador del proyecto, de solo lectura

Fecha: 2026-12-19. Aprobado por Francisco en la conversación.

## Para qué

Francisco quiere ver el árbol de carpetas del proyecto abierto en PactoCode, pulsar un fichero y leerlo, con los `.md`
formateados. Sobre todo para leer documentos (`CLAUDE.md`, `UX.md`, specs) y echar un vistazo a un fichero sin salir de
PactoCode. Para editar, un botón abre el proyecto en VS Code o en el editor que elija.

## Objetivos

- Una pestaña nueva, **Ficheros**, en la barra de modos de cada proyecto (junto a Entender, Preguntar…).
- Árbol a la izquierda del lienzo: lo que sigue git más lo nuevo sin ignorar (`git ls-files -co --exclude-standard`);
  sin git, se recorre la carpeta saltando `.git`, `node_modules`, `target`, `__pycache__`, `.venv`. Cuadro para filtrar
  por nombre. Carpetas plegables, abiertas hasta el fichero elegido.
- En el centro, el fichero entero con números de línea. Los `.md` se ven formateados (títulos, listas, tablas, código,
  enlaces, imágenes del propio proyecto), con un botón «Texto» para verlos en bruto. Los enlaces relativos a otros
  ficheros del proyecto se abren en el mismo explorador; los de fuera, en el navegador.
- Imágenes (png, jpg, gif, svg, webp) se ven. Binarios y ficheros de más de 2 MB: se dice qué son y su tamaño, no se abren.
- Panel de la derecha: las piezas del mapa que citan ese fichero (y en qué líneas), cada una lleva a su sitio en el mapa.
  Al revés: el visor de fragmentos que sale al pulsar una cita `fichero:línea` gana «Abrir entero», que trae aquí en esa línea.
- Botón **«Abrir en el editor»**: lanza el editor elegido con la carpeta del proyecto y, si hay un fichero abierto, en ese
  fichero y línea. Junto al botón, un selector con los editores que hay en la máquina (VS Code `code`, VSCodium `codium`,
  Cursor `cursor`, Zed `zed`, Sublime `subl`, Kate `kate`, gedit `gedit`) más «Otro…» (una orden con `{carpeta}`,
  `{fichero}` y `{linea}`). La elección se guarda por máquina en `editor.json` de la carpeta de datos.
- La URL recuerda el fichero abierto (`#sis/ficheros/nivel` y el fichero en `S`), y volver a la pestaña lo deja donde estaba.

## Normas (lo que no se negocia)

- Solo lectura: ninguna ruta escribe en el proyecto.
- Solo dentro de las carpetas del proyecto (`sistema.fuente.ruta` y `junto`, como `nucleo::fragmento`): rutas
  canonizadas, sin `..`, sin enlaces simbólicos que salgan.
- Secretos tapados en cualquier fichero, con las mismas reglas que `nucleo::fragmento` (`tapar`, bloques PEM, líneas
  que el modelo marca como secretas). Los `.env*` se tapan enteros salvo los nombres de las variables.
- Solo desde el ordenador: `/api/ficheros*` y `/api/editor*` entran en `aparatos::solo_ordenador`, como las consolas.

## No objetivos

- Editar, crear, renombrar o borrar ficheros.
- Resaltado de sintaxis (más adelante, si hace falta).
- Buscar dentro del contenido de los ficheros (ya está `buscar` y el agente).
- Ver diferencias de git.

## Enfoques considerados

1. **Pestaña de modo con árbol en el lienzo y el panel para las piezas (elegido).** Reutiliza el lienzo ancho para leer
   y el panel para lo propio de PactoCode: qué piezas citan el fichero.
2. Botón en la franja, como Consolas: compite con las consolas por el sitio de abajo y es poco alto para leer.
3. El contenido en el panel de la derecha: 430 px es estrecho para código y documentos.

## Cómo (decisiones de quien construye, marcadas como tales)

- Núcleo en Rust (`nucleo::ficheros`): `arbol(m) -> Value` y `leer(m, ruta) -> Value` (líneas tapadas, tipo, tamaño),
  con pruebas. Servidor: `GET /api/ficheros?sis=` y `GET /api/ficheros/leer?sis=&ruta=`, imágenes por
  `GET /api/ficheros/crudo?sis=&ruta=` (solo extensiones de imagen, con su tipo MIME).
  `POST /api/editor/abrir {sis, ruta?, linea?}` y `GET/POST /api/editor` para la elección.
- Markdown con un pintor propio y pequeño en `plantilla.html` (sin librerías: la CSP no deja cargar nada de fuera), que
  escapa todo el texto y solo genera etiquetas conocidas.
- El editor se lanza con `crate::orden` (entorno limpio fuera de la AppImage), sin shell: la orden «Otro…» se parte en
  palabras y se sustituyen los marcadores, nunca se pasa a `sh -c`.
- Una herramienta MCP no hace falta: el agente ya lee ficheros por su cuenta.

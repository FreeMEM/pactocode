# Ventanas: sacar la franja y abrir más PactoCode, para repartirlo en tres monitores

Fecha: 2026-12-19. Estado: propuesto, pendiente de que Francisco lo apruebe.

## Para qué

Francisco usa la aplicación compilada en shiva, que abre una ventana sobre el servidor de pegaso a través de un túnel
ssh (`main.rs`: si el puerto está ocupado, "abro una ventana sobre él"). Quiere repartir PactoCode en sus tres
monitores:

- sacar la franja de abajo (barra del agente, Consolas, Peticiones, columna de proyectos) a otra ventana;
- devolverla a su sitio cuando quiera.

## Enfoques

1. **Partes sueltas de una misma PactoCode** (mapa, franja y panel derecho, cada una en su ventana). Descartado: el
   panel cambia con cada clic en el mapa, y coordinar tres trozos de la misma página entre ventanas es frágil.
2. **Ventana de la franja más ventanas completas (elegido).** La franja se saca a una ventana propia. Además, un botón
   «Nueva ventana» abre otra PactoCode entera e independiente: otro proyecto, otro modo o Ficheros abierto. Cada
   ventana se sostiene sola.
3. **Solo en el navegador** (`window.open` sin la aplicación). Descartado como objetivo: Francisco usa la aplicación.
   Aun así funciona igual en el navegador, gratis.

## Cómo se ve

- **En la franja**, junto a Consolas, un botón «⧉ Sacar».
  - Abre una ventana nativa con solo la franja, que ocupa toda la ventana: consolas más altas, columna de proyectos y
    peticiones.
  - En la principal, la franja se queda en una tira fina: «Agente y consolas en otra ventana · Devolver».
- **Devolver**: el botón de la tira o el de la ventana suelta, o cerrar la ventana suelta. La franja vuelve abajo, con
  las mismas consolas, sin cortarse: viven en el proceso `--consolas` y solo se reconectan.
- **«Nueva ventana»**, en la barra de arriba, abre otra PactoCode completa en el mismo proyecto y modo, para cambiarla
  después.
- **Al reabrir la aplicación**, la franja vuelve suelta si estaba suelta (se guarda en `localStorage`). La ventana se
  abre en la posición que tenía, si el gestor de ventanas lo permite.

## Cómo se hace

- **Página.**
  - Una vista `#franja` (o `?vista=franja`) que pinta solo la franja a pantalla completa, con el mismo código de
    consolas, peticiones y columna.
  - Las ventanas se hablan con `BroadcastChannel('pactocode')`, que es del mismo origen y funciona en la aplicación y
    en el navegador: suelta/devuelta, «ir a este proyecto» desde la columna de la suelta, y el foco de una consola.
  - Si la suelta deja de latir (se cerró o se colgó), la principal recupera la franja.
- **Aplicación (Tauri 2.13).** En `main.rs`, `.on_new_window(...)` sobre la ventana "principal":
  - un `window.open` al mismo origen crea una ventana nativa nueva con `with_related_view` (en Linux hace falta) y
    título «PactoCode · Agente y consolas» o «PactoCode»;
  - otro origen se abre en el navegador del sistema, como ahora los enlaces.
  - Así funciona igual con el servidor propio y con el de pegaso por el túnel.
- **Seguridad.** Las ventanas nuevas solo cargan el mismo origen que la principal y no ganan permisos. La puerta del
  móvil no cambia: las consolas siguen siendo solo del ordenador.

## Para tenerlo en shiva

La parte de la página la sirve pegaso, así que basta con reiniciar su servicio. Pero abrir ventanas nativas desde la
aplicación necesita el código nuevo de `main.rs` en el binario de shiva: hace falta una release y
`pactocode-actualizar` allí. Hasta entonces, en la aplicación vieja, `window.open` no haría nada. Por eso el botón
solo sale cuando la ventana puede abrirse: si `window.open` devuelve `null`, se dice «Actualiza PactoCode en este
ordenador para sacar ventanas».

## Fuera

- Sacar el mapa o el panel derecho sueltos (enfoque 1).
- Recordar la disposición exacta en cada monitor: depende del gestor de ventanas. Se intentará guardar la posición,
  sin prometerla.

## Pruebas

- Una prueba en Chrome sin ventana (`probar-ventanas.mjs`) cubre:
  - sacar la franja y ver la tira en la principal;
  - que la consola sigue viva y sin repintados raros en la suelta;
  - devolverla con el botón y cerrando la suelta;
  - que si la suelta deja de latir, la principal recupera la franja;
  - «Nueva ventana».
- En la aplicación, a mano en pegaso y luego en shiva tras la release.

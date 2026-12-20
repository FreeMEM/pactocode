# Bandeja de avisos — diseño breve

Aprobado por Francisco el 2026-12-19 («sí me vale como me propones para no mezclar»). Cambio `bandeja-avisos` del modelo pactocode.

## Por qué

La columna de la derecha mezclaba el proyecto con los mensajes de los agentes: «El agente te señala» iba encima del modo, se cerraba con × y desaparecía. Un `senalar` sin sistema se pegaba al proyecto que estabas mirando (un mensaje de PactoCode salió en Tachyon). Y los cambios de PactoCode se guardaban en el modelo de Pacto, porque su carpeta contiene `pactocode/`.

## Qué se construye

1. **Panel solo del proyecto.** La tarjeta «El agente te señala» sale del panel. El mapa sigue resaltando las piezas del último aviso sin leer del proyecto que miras.
2. **Bandeja «Avisos (N)»** en la barra de arriba (N = sin leer). Abre un diálogo con los mensajes de los agentes agrupados por proyecto («Sin proyecto» al final). Cada aviso lleva texto (con citas enlazadas), hora, la carpeta de la sesión que lo dijo, «Verlo en el mapa» (proyecto, modo, recorrido, dato y piezas) y «Leído». Cada grupo tiene «Marcar todo leído». Cerrar es marcar leído: no se borra. El aviso flotante y la franja siguen igual.
3. **Guardado en el servidor**, en `estado.json` (clave `senales`), como las peticiones. Tope: los 200 últimos. Rutas: `GET /api/senales`, `POST /api/leido` (`{ids}` o `{sis}`); evento SSE `senales` con la lista entera; el evento `foco` sigue saliendo (con `id`).
4. **Proyecto por carpeta.** `senalar` sin sistema (o con uno que no existe) se asigna al sistema abierto cuya `fuente.ruta` contiene la carpeta de la sesión, el más concreto (ruta más larga); si ninguno, «Sin proyecto» (`sis` vacío). Nunca al que se está mirando. Las respuestas de `resolver_peticion` también entran en la bandeja, con su sistema.
5. **Aviso en `cambiar_modelo`.** Si un cambio que se guarda en un sistema cita solo ficheros (`riesgos[].codigo[].ruta`, `codigo[].ruta`) que caen dentro de otro sistema abierto más concreto, la respuesta lo avisa: «¿no va en el modelo de X?». Avisa, no impide.
6. **Datos:** los cambios de PactoCode que hoy están en el modelo de Pacto (prototipo) pasan al modelo pactocode.

## Enfoques

- Guardar los avisos solo en la página (como ahora, `S.focos`): sin historial entre recargas ni entre pantallas. Descartado.
- **Guardarlos en el servidor** (elegido): una sola verdad para todas las pantallas y el móvil, sobrevive a reinicios.
- Mezclarlos con «Te necesita» (avisos de consolas): son cosas distintas (una consola espera algo de ti frente a un agente te cuenta algo). Descartado.

## Lo que queda al constructor

Aspecto del diálogo, textos menores, nombre interno (`senales`, para no chocar con `avisos` de las consolas).

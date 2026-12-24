# Modelo del sistema, versión 0

Es lo único que la interfaz necesita leer. No necesita el código. Cualquier lenguaje puede producirlo:

- **Pacto**: exacto, porque los efectos y las llaves están en las firmas.
- **Otros lenguajes**: aproximado, sacado de analizar el código, de observar la ejecución (trazas) y de lo que
  escribe una persona o un agente leyendo el código.

Cada hecho dice de dónde sale, en el campo `origen`, para que la interfaz distinga lo seguro de lo deducido:

| `origen` | Quiere decir |
|---|---|
| `firma` | Declarado en una firma de Pacto. Seguro. |
| `analisis` | Sacado del código por un programa (por ejemplo, `extraer_django.py`). |
| `traza` | Visto en una ejecución real. |
| `lectura` | Escrito por una persona o un agente que leyó el código. Lleva siempre `codigo`. |
| `diseno` | Diseñado pero aún no existe. Se dibuja con borde discontinuo. |

`codigo` es una lista de `{"ruta": "...", "linea": N}`: el sitio exacto donde se puede comprobar el hecho.

## Forma

```json
{
  "version": 0,
  "sistema": {"nombre": "", "que": "", "fuente": {"repo": "", "commit": "", "ruta": "", "junto": [], "fuera": []}},
  "capas":   [{"id": "", "nombre": ""}],
  "piezas":  [{"id": "", "nombre": "", "tipo": "", "capa": "", "que": "", "codigo": [], "origen": ""}],
  "conexiones": [{"de": "", "a": "", "efecto": "", "protocolo": "", "lleva": "", "codigo": [], "origen": ""}],
  "datos":   [{"id": "", "nombre": "", "sensible": false, "donde": [""], "vida": "", "ven": [""], "sale_fuera": "", "codigo": [], "origen": ""}],
  "promesas":[{"id": "", "frase": "", "cumple": [], "pruebas": [], "estado": "comprobada | parcial | sin prueba | rota",
              "comprobaciones": [{"fecha": "AAAA-MM-DD", "commit": "", "quien": "agente | persona", "estado": ""}]}],
  "roles":   [{"id": "", "nombre": "", "puede": [""], "codigo": []}],
  "recorridos": [{"id": "", "nombre": "", "pasos": [
      {"de": "", "a": "", "tipo": "peticion | respuesta | datos | evento | externo | senal",
       "s": "frase simple", "m": "frase media", "av": "detalle técnico", "lleva": "", "codigo": {"ruta": "", "linea": 0}}
  ]}],
  "cambios": [{"id": "", "titulo": "", "estado": "propuesto | aplicado | rechazado", "hallazgos": ["frase del problema que arregla"],
               "commit": "", "piezas": {}, "conexiones": {}, "datos": {}, "promesas": {}, "recorridos": {}}],
  "hallazgos": [{"tipo": "seguridad | flujo | muerto | rendimiento | fiabilidad | documentacion | otro", "gravedad": "alta | media | baja",
                 "id": "", "frase": "", "piezas": [], "codigo": [], "verificado": false, "arreglo": "", "nota": "",
                 "estado": "abierto | arreglado | aceptado", "auto": false,
                 "pruebas": [{"donde": "ruta:línea", "commit": "", "fecha": "AAAA-MM-DD", "quien": "analizar | agente | persona"}]}],
  "mediciones": [{"de": "", "a": "", "pieza": "", "recorrido": "", "p50_ms": 0, "p95_ms": 0, "max_ms": 0, "muestras": 0,
                  "fuente": "prueba | traza | registro | estimacion", "cuando": "", "como": "", "trafico": 0, "commit": "",
                  "antes": [{"cuando": "", "p50_ms": 0, "p95_ms": 0, "muestras": 0, "fuente": "", "commit": ""}]}],
  "pantallas": [{"id": "", "nombre": "", "ruta": "", "pieza": "", "captura": "fichero en capturas/", "que": "",
                 "zonas": [{"nombre": "", "hace": "", "caja": [0, 0, 0, 0], "recorrido": "", "piezas": []}]}],
  "tareas":  [{"id": "", "nombre": "", "cuando": "cada día a las 03:00", "pieza": "donde corre", "piezas": ["a qué afecta"],
               "que": "", "codigo": [], "origen": ""}],
  "alertas": [{"id": "", "nombre": "", "gravedad": "critica | aviso | info", "area": "copias, seguridad…", "piezas": [],
               "que": "qué significa", "accion": "qué hacer", "estado": "ok | disparada | sin datos", "desde": "", "codigo": []}]
}
```

Una pieza puede llevar `estado` cuando se opera el sistema en marcha:
`{"salud": "ok | aviso | caida | parada", "detalle": "", "cuando": "", "fuente": "prometheus | claude | manual"}`.
Lo pone Claude (por MCP) o un conector de solo lectura; el modo Operar colorea el mapa con él.

`sistema.proyecto` (opcional) dice a qué proyecto pertenece un sistema, para agruparlo en Inicio y en el selector.
Si falta, se deduce de la carpeta del código (`~/Projects/<proyecto>/...`) y de los enlaces con otros sistemas.

Una pieza puede llevar `enlace` a otro sistema: `{"sistema": "infra-parques", "pieza": "ct121", "como": "corre en"}`.
Sin `pieza`, lleva al sistema entero (un contenedor que dentro tiene una aplicación con su propio mapa). Basta con
ponerlo en un lado: la interfaz enseña también el camino de vuelta. Si el otro sistema no está abierto, lo dice.

Una medición con `pieza` y sin `de`/`a` es el tiempo de una pieza entera (lo saca `importar_registro` de un registro
de acceso, cruzando cada petición con la ruta y la vista que la atiende); su `trafico` es el del minuto punta, en
peticiones por segundo, y Medir lo usa si la pieza no tiene `carga.trafico`.

Y `carga`, para simular más tráfico en Medir:
`{"capacidad": 0, "trafico": 0, "unidad": "peticiones/s", "como": "", "origen": "", "cuando": "", "codigo": []}`.
`capacidad` es lo que aguanta (medido con una prueba, o sacado de la configuración: procesos de gunicorn, tamaño del
pool de la base de datos, límites de la cola); `trafico`, lo que recibe hoy en hora punta (de registros de acceso o
del código). Los dos son números de 0 en adelante y van en la misma unidad. Si una pieza tiene capacidad pero no
tráfico, Medir lo estima con lo que le llega de quien la llama, y lo dice.

Tipos de pieza: `pantalla`, `app`, `api`, `modulo`, `trabajador`, `planificador`, `db`, `cache`, `cola`, `ficheros`, `externo`;
para infraestructura, `nodo`, `contenedor`, `maquina`, `red`, `almacen`, `copias`, `vigilancia`.

Efectos: los mismos nombres que en Pacto (`db.read`, `db.write`, `cache.read`, `queue.push`, `net.send`, `fs.write`,
`mail.send`, `push.send`...). En Pacto salen de `effects { ... }`; en otros lenguajes, del análisis o de la lectura.

Reglas:

- Un cambio lleva `estado`: `propuesto` mientras espera la decisión de la persona en Revisar, `aplicado` cuando ya está en
  el código y `rechazado` si lo descartó. Si arregla problemas apuntados, `hallazgos` lleva sus frases exactas: Auditar
  enseña la propuesta junto a cada problema y, al aplicarla, esos problemas se marcan como arreglados.
- En un hallazgo, `arreglo` es el consejo de cómo arreglarlo y `nota` es el porqué de lo que se decidió: por qué se
  aceptó, por qué es un falso aviso o cómo se arregló. La nota la escribe quien decide (la persona en Auditar o el agente
  con `cambiar_modelo`) y `analizar` no la toca; el consejo de un aviso automático sí lo reescribe en cada pasada. De un
  aviso automático, `analizar` conserva `estado`, `nota`, `verificado`, `pruebas` e `issue`. Lo reconoce por su `id`
  (los que cuentan, como "8 consultas…", lo llevan: la cifra cambia con el código) o, sin id, por la frase y las piezas.
  Si su frase cambia y cita ficheros que antes no, uno aceptado se reabre con la frase de antes en la nota. Un aviso
  viejo con el porqué escrito en `arreglo` (estado puesto o verificado) lo pasa a `nota` la primera vez.
- `cambiar_modelo` busca un hallazgo por su `id` si lo lleva y, si no, por la frase; si varios tienen la misma frase,
  por sus `piezas`, y si aun así no sabe cuál, no elige: lo dice. Un cambio puede nombrar en `hallazgos` frases o ids.
- Un hallazgo lleva en `pruebas` cada vez que alguien lo vio: dónde, en qué commit, qué día y quién (`analizar`, un
  agente o la persona). No se escribe a mano: `cambiar_modelo` y `analizar` la añaden al poner un problema que ya estaba
  (la misma frase, o una cita a tres líneas o menos y la mitad de las palabras en común) en vez de repetirlo; si quien y
  commit son los de la última, solo cambia su fecha. Uno aceptado sigue aceptado; uno arreglado que se vuelve a ver se
  reabre. Un problema abierto cuyo código citado ha cambiado desde el commit de su última prueba (o, sin pruebas, desde
  `sistema.fuente.commit`) queda **por comprobar**: lo dicen `/api/frescura` (`por_comprobar`), Auditar y el mapa.
- Una promesa lleva en `comprobaciones` cada vez que alguien la miró: `{fecha, commit, quien, estado}` (el estado en que
  la dejó). Tampoco se escribe a mano: `cambiar_modelo` la añade al poner o ajustar una promesa con `estado` (`quien` en
  el valor dice quién, por defecto agente, y no se guarda en la promesa), y la conserva aunque la promesa se sustituya
  entera. Ojo: `pruebas` de una promesa no es esto, sino dónde está el test que la cubre. Una promesa cuyo código o
  prueba citados (`codigo`, `cumple`, `pruebas`, `prueba`, también "fichero:línea" dentro de un texto) ha cambiado desde
  su última comprobación (o desde `sistema.fuente.commit`) queda **por comprobar** (`promesas_por_comprobar`, con su id o
  su frase), aunque estuviera comprobada.
- Una medición de lo mismo (el mismo recorrido, la misma conexión `de→a` o la misma pieza) no pisa la anterior sin
  más: la nueva la sustituye y la vieja pasa a `antes` (`{cuando, p50_ms, p95_ms, max_ms, muestras, fuente, commit}`, las
  10 últimas), para ver si mejora o empeora. `cambiar_modelo` le pone `commit` (el de ahora) si no lo trae; las de
  `importar_registro` e `importar_trazas` no lo llevan, porque miden lo que corre en producción, y solo juntan con las de
  su misma fuente. Una medición con `commit` cuyo código (el de sus piezas o los pasos de su recorrido) ha cambiado
  desde entonces queda **por comprobar** (`mediciones_por_comprobar`: su recorrido, `de→a` o su pieza).
- Los ids son cortos y estables: la interfaz los usa para enlazar piezas, datos, recorridos y cambios.
- Ningún texto lleva HTML: la interfaz lo escapa todo.
- Un recorrido solo usa piezas que existen en `piezas`.

`sistema.fuente.ruta` es la carpeta del código. `sistema.fuente.junto` lista otras carpetas con código del mismo
sistema, cuando el frontend y el backend viven en repositorios distintos: la herramienta `rutas` las cruza juntas
(lo mismo que `pactocode --rutas FRONTEND BACKEND`). `sistema.fuente.commit` es el commit en que se hizo o se puso
al día el modelo: con él, PactoCode dice qué ficheros citados han cambiado desde entonces (`/api/frescura` y la
segunda línea de la herramienta `mapa`). Quien ponga al día un modelo debe actualizarlo. `sistema.fuente.prefijo`
(opcional) es el nombre que llevan delante las citas de la carpeta principal cuando no coincide con el de la carpeta:
Visor3d cita "Visor3d-ciudad/src/proxy.js" y su copia está en `Visor3d-ciudad-copia`. `sistema.fuente.fuera`
(opcional) lista subcarpetas de `ruta`, relativas a ella, que los análisis automáticos no miran (hallazgos,
conexiones por rutas, tareas, alertas e inventario) porque tienen su propio mapa: el de AliadaOS, cuya carpeta es el
repositorio de Pacto, deja fuera `pactocode/`. Las citas también se pueden
abrir desde la pantalla (`/api/fragmento`): solo las que el modelo cita y dentro de estas carpetas.

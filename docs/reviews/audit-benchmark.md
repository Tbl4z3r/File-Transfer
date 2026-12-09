# Auditoría PC a PC — benchmark de fase 3

Base: `0192e24`; rama `task/audit-benchmark`. Medición real en Cloud Linux, release, HTTPS/TLS sobre `127.0.0.1`. No es rendimiento de una LAN física ni una prueba de Windows o Android. No se ha cambiado transporte, frontend, buffers ni política de progreso.

## Harness y método

`apps/windows/core/examples/benchmark_pc.rs` usa **PcClient y Engine reales**, con pin y validación TLS de producción. El receptor se limita a localhost. La aceptación automática existe solo en este ejemplo privado; no cambia la aplicación. Se crea un Engine/sesión/vínculo nuevo por corrida, se excluye su preparación del tiempo de envío y la tarea de autoaceptación termina al aprobar la única solicitud. El callback de progreso solo toma tiempos y contadores, sin UI ni IPC.

`scripts/integration/benchmark_pc.py` prepara datos deterministas, calcula hashes externos al envío, rota el orden de los tres casos y elimina únicamente su directorio temporal. Conserva como máximo un destino recibido. Los casos ejecutados tres veces son:

- archivo grande: 1.073.741.824 bytes (1 GiB);
- lote: exactamente 64 archivos de 1.048.576 bytes, 67.108.864 bytes en total;
- ZIP_STORED: exactamente esos mismos 64 nombres y contenidos, sin compresión, 67.115.542 bytes (6.678 bytes de estructura ZIP).

La generación realmente escribió los bytes, sin archivo disperso. Había 4.788.084.736 bytes libres antes de preparar fixtures: no fue necesario bajar a 256 MiB. El script reduce el grande a 256 MiB solo si no caben fuentes, un destino y un margen de 512 MiB; registra la razón en JSON. Las fuentes se hashean antes de las corridas y cada destino después de terminar sus cronómetros; se verificó también cada entrada descomprimida del ZIP contra el archivo original. Las tres corridas de cada caso confirmaron todos sus archivos y sus SHA-256.

Preparación única, fuera del envío: fuentes **0,284195 s**, ZIP **0,118044 s**. El ZIP se preparó una vez y se reutilizó idéntico en sus tres envíos. Las fechas ZIP pueden variar al regenerar fixtures; su contenido se vuelve a comprobar en cada ejecución.

## Límites de los intervalos

Todos los tiempos usan reloj monotónico. La suma se obtiene por archivo y se agrega para el lote:

- **Control previo**: desde `send` hasta el primer evento streaming y, entre archivos, desde la confirmación previa hasta el primer streaming siguiente. Incluye creación/start, aceptación, sondeo normal de 500 ms, validación/open y lectura del primer bloque. No se atribuye ese primer bloque a una fase de red aislada.
- **Emisión**: primer evento streaming → último bloque cedido por el stream. Incluye lectura, SHA-256 incremental del emisor y trabajo TLS/red que ocurre en paralelo. No es una medición de bytes confirmados en la NIC. Para 1 MiB, los primeros 64 KiB están en control previo; la tasa de emisión usa el tamaño completo y por eso tiene un sesgo de aproximadamente 6,7 % en los pequeños. Se requiere más de 64 KiB por archivo para observar dos eventos distintos.
- **Postcuerpo→ack PUT**: último bloque cedido → primer `awaiting_verification`. Incluye bytes todavía en colas del cliente/TLS/red, recepción y hash remotos restantes, `flush`/`sync_all`, respuesta del PUT y validaciones locales. No se puede descomponer con exactitud en disco frente a red sin instrumentar los extremos; no se presenta como tiempo puro de disco.
- **Complete/control final**: ack PUT → evento con `verified_files` incrementado. Incluye POST complete, publicación sin sobrescritura y respuesta. **Postcuerpo→confirmado** suma las dos fases anteriores.
- **Total/MiB/s total**: `send` → retorno confirmado de toda la selección, incluyendo control y aceptación. Inspección inicial de la selección y preparación de sesión se registran aparte. El residuo de retorno después de la última confirmación fue 0,003–0,009 ms.

La CPU es **user + system de todo el proceso Linux**, incluidos hilos emisor y receptor, leída de `/proc/self/stat` justo antes y después de `send`, con `SC_CLK_TCK=100` (resolución de 10 ms). No incluye generar fixtures, empaquetar ZIP, inspección previa, pairing ni verificación externa. El porcentaje es CPU/tiempo de pared; 100 % equivale a un núcleo, puede superar 100 %.

## Entorno observado

2026-12-08, Linux 6.18.64 x86_64/glibc 2.41, VM KVM, AMD EPYC 9V74 80-Core Processor, **3 CPU lógicas visibles**, cgroup `cpu.max=200000 100000` (cuota equivalente a 2 CPU), `memory.max=8589934592` (8 GiB). Tokio: dos workers; emisor y receptor comparten proceso, CPU, caché y filesystem overlay. Rust **1.100.0**, dependencias del lock, compilación `--release --locked`. Los datos ya estaban en caché tras generarlos/hashearlos; no se vació la caché. `sync_all` de producción se ejecuta, pero no acredita latencia o persistencia de un SSD físico del usuario.

## Resultados

Mediana [mínimo–máximo], tres corridas por tipo. MiB = 1.048.576 bytes.

| Caso | Total s | MiB/s total | Emisión MiB/s | CPU user+sys s | CPU % |
|---|---:|---:|---:|---:|---:|
| grande | 2.349 [2.300–2.962] | 436.0 [345.7–445.2] | 605.1 [450.9–638.9] | 3.330 [3.190–4.330] | 144.8 [135.8–146.2] |
| 64-pequenos | 0.845 [0.795–0.871] | 75.7 [73.5–80.6] | 538.1 [513.5–616.4] | 0.360 [0.310–0.390] | 42.6 [39.0–44.8] |
| zip-stored | 0.631 [0.620–0.658] | 101.5 [97.3–103.2] | 579.6 [467.2–659.1] | 0.210 [0.200–0.280] | 33.3 [32.3–42.6] |

| Caso | Control previo s | Emisión s | Postcuerpo→ack PUT s | Complete s | Postcuerpo→confirmado s |
|---|---:|---:|---:|---:|---:|
| grande | 0.502 [0.502–0.502] | 1.692 [1.603–2.271] | 0.187 [0.103–0.242] | 0.002 [0.001–0.002] | 0.188 [0.105–0.244] |
| 64-pequenos | 0.577 [0.566–0.581] | 0.119 [0.104–0.125] | 0.091 [0.071–0.106] | 0.059 [0.054–0.059] | 0.150 [0.125–0.165] |
| zip-stored | 0.502 [0.502–0.502] | 0.110 [0.097–0.137] | 0.018 [0.017–0.019] | 0.001 [0.001–0.001] | 0.019 [0.018–0.020] |

| Caso | Inspección ms | Preparar sesión/TLS/pair ms | Eventos por corrida | Confirmados |
|---|---:|---:|---:|---:|
| grande | 0.036 [0.030–0.040] | 3.375 [2.874–4.337] | 16388 | 1 |
| 64-pequenos | 0.619 [0.611–0.731] | 3.789 [3.173–4.724] | 1154 | 64 |
| zip-stored | 0.046 [0.036–0.143] | 3.536 [3.303–52.407] | 1029 | 1 |

Datos por corrida (orden rotado: grande/pequeños/ZIP, pequeños/ZIP/grande, ZIP/grande/pequeños):

| Repetición/caso | Total s | Emisión s | Postcuerpo→confirmado s | CPU s | MiB/s total |
|---|---:|---:|---:|---:|---:|
| 1/grande | 2.961859 | 2.271230 | 0.188167 | 4.33 | 345.729 |
| 1/64-pequenos | 0.794534 | 0.103821 | 0.125054 | 0.31 | 80.550 |
| 1/zip-stored | 0.657968 | 0.136988 | 0.019043 | 0.28 | 97.279 |
| 2/64-pequenos | 0.870647 | 0.124636 | 0.164684 | 0.39 | 73.509 |
| 2/zip-stored | 0.630894 | 0.110424 | 0.018054 | 0.21 | 101.453 |
| 2/grande | 2.299884 | 1.692410 | 0.105396 | 3.33 | 445.240 |
| 3/zip-stored | 0.619947 | 0.097114 | 0.020493 | 0.20 | 103.245 |
| 3/grande | 2.348551 | 1.602644 | 0.243730 | 3.19 | 436.013 |
| 3/64-pequenos | 0.845304 | 0.118947 | 0.149705 | 0.36 | 75.712 |

En este entorno, el ZIP reduce la mediana del tiempo de envío unos 0,214 s frente al lote. Al sumar su preparación única de 0,118 s, la ventaja baja a unos 0,096 s; no se midió extraer el ZIP. La diferencia observada está sobre todo en control/confirmaciones por archivo, mientras las tasas de emisión se solapan. No justifica activar compresión/empaquetado automático, cambiar tamaños de bloque o afirmar una velocidad LAN. Tampoco se compara esta fase con una versión previa al arreglo de plazos.

## Integridad

SHA-256 del grande: `2c06ade942ee3f17a048dd1064b2fab046a4bb95386d8bb41b68dc6711ac2af3`.

Manifiesto de los 64 pequeños: `fbcb990a38339b88fd95523018dc4a617f9eb9e8925b47099a45a6da22894e06`. Se ordenan por nombre y se hashea UTF-8 de `nombre\0tamaño\0sha256\n` por archivo. No depende de las fechas.

SHA-256 del ZIP de esta ejecución: `1a8d520b5dee695cdd9451e3599bb7b1b27500aec3eadb671fe9c384d21fb557`. Los nueve destinos coincidieron con los hashes de sus fuentes. El JSON producido por el script conserva cada SHA individual, manifiestos y valores sin redondear.

## Repetir en Cloud

Desde la raíz del repositorio:

```sh
export RUSTUP_HOME=/workspace/toolchains/rustup
export CARGO_HOME=/workspace/toolchains/cargo
export PATH=/workspace/toolchains/cargo/bin:$PATH
export CARGO_TARGET_DIR=/workspace/toolchains/core-target
python3 scripts/integration/benchmark_pc.py --output /tmp/benchmark-pc.json
```

El script compila el ejemplo en release o permite `--binary RUTA` para usar uno ya compilado; tres repeticiones es el valor por defecto. Usa exclusivamente HTTPS loopback y conserva las validaciones de producción. La salida JSON debe guardarse fuera del repositorio para no versionar artefactos. Fixtures y destinos temporales se eliminan al terminar.

Verificaciones realizadas: compilación release del ejemplo, nueve envíos release con SHA-256 independiente, Clippy del ejemplo con `-D warnings`, `cargo fmt --check`, `git diff --check` y `python3 -m py_compile`. Se ejercitó también `--prepare-only` con 256 MiB y 64×128 KiB para comprobar el modo de fixtures persistentes. No se ha ejecutado el ejemplo en Windows ni se han vuelto a ejecutar pruebas ajenas a este harness sin cambios en producción.

## Procedimiento pendiente: dos Windows físicos

1. Usar el mismo commit de la aplicación en ambos PC y compilación release. Anotar `winver`, CPU/RAM, tipo y espacio de ambos discos, antivirus, plan de energía, interfaces, velocidad de enlace y si hay Wi-Fi/Ethernet. Mantener esos factores y cerrar transferencias ajenas durante las nueve corridas.
2. Preparar una vez las fuentes en el emisor con Python 3: `python scripts/integration/benchmark_pc.py --prepare-only C:\FTBench\source --output C:\FTBench\sources.json`. Esto no ejecuta el harness ni necesita Rust. Se obtiene el grande, los 64 pequeños y su ZIP_STORED exacto. Guardar hashes antes de medir.
3. Abrir ambas aplicaciones. Vincular mediante el código obtenido directamente del receptor y mantener comprobación TLS/subred normal. Crear un destino vacío distinto por corrida. Este ensayo usa consentimiento normal de la aplicación; no se activa autoaceptación en la aplicación ni se expone el ejemplo loopback a la LAN.
4. Enviar tres veces cada caso con el orden rotado de la tabla. En el caso del lote seleccionar solo los 64 pequeños, sin el ZIP ni el grande. En el caso ZIP seleccionar solo `pequenos.zip`. Mantener una sola transferencia activa y borrar el destino de la corrida anterior después de verificarlo.
5. Registrar vídeo o tiempos monotónicos de: inicio de solicitud, aceptación, primer avance, 100 % de bytes, verificación y confirmación final. Separar tiempo de decisión humana y preparación del ZIP del tramo envío→confirmación. La UI tiene resolución de sondeo: esta observación no reproduce la precisión de los eventos internos del harness. No llamar «disco» al tramo 100 %→confirmado. Si se requieren los mismos intervalos exactos del harness a través de la LAN, hará falta instrumentación local de los extremos en otro cambio revisado.
6. Capturar en cada PC `TotalProcessorTime.TotalSeconds` del proceso nativo y de los procesos WebView que le pertenecen antes/después de cada corrida (Administrador de tareas/PowerShell); conservar los PID exactos. Sumar los del emisor y receptor para CPU combinada y usar el tiempo de pared para CPU %. No mezclar datos de otra instancia. Registrar por separado el core/nativo y la UI si se desea compararlos con este harness sin frontend.
7. Tras terminar cada cronómetro, ejecutar `Get-FileHash -Algorithm SHA256` sobre cada origen y destino, contrastar nombres/tamaños/hash y el manifiesto agregado de los 64. Para un ZIP regenerado usar su SHA de `sources.json`, ya que sus fechas pueden cambiar el contenedor. Verificar las 64 entradas extraídas fuera del tiempo de envío; medir extracción como fase adicional si interesa el tiempo hasta archivos utilizables.
8. Publicar las nueve corridas y medianas/rangos, sin convertir los resultados Cloud en referencia de ancho de banda. Repetir aparte en sentido inverso para identificar diferencias de disco/red entre PC.

## Revisión de buffers, progreso y SAF

Windows PC usa bloques de **64 KiB** (`model::BUFFER_SIZE`) y SHA-256 incremental. El servidor consume/escribe por bloques y ejecuta `flush`/`sync_all` antes del ack PUT. El emisor produce un evento por bloque y dos eventos de verificación por archivo; se observaron 16.388 eventos para 1 GiB y 1.154 para el lote. El shell conserva la última instantánea de progreso; este harness no mide su mutex, IPC, renderizado ni WebView. La tasa de eventos puede ser una hipótesis para medir en Windows, no evidencia suficiente para cambiarla ahora.

Android `ProtocolClient` también usa 65.536 bytes y la UI limita avances ordinarios a unos 100 ms. `ReceiveStorage.publish` abre un documento SAF nuevo y llama `VerifiedCopy.copy`, con buffer de 64 KiB: vuelve a leer el temporal, escribir el destino y calcular/verificar SHA-256 antes de `flush`/cierre. Es una segunda pasada completa de publicación, de memoria acotada; el proveedor SAF y el disco pueden dominar ese tramo. Windows publica su temporal con `persist_noclobber`; no es el mismo camino SAF. No se midió Android ni se eliminó esa copia de seguridad. La prueba física Android pendiente debe separar descarga al temporal, copia/publicación SAF y confirmación remota y mantener sus comprobaciones de tamaño, hash, colisión y limpieza.

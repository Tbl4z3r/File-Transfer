# Auditoría de transporte PC a PC — fase 1

Base: `6605514`. Rama de revisión: `task/audit-transporte`.

## Hallazgo y corrección

`apps/windows/core/Cargo.lock` fija Reqwest **0.12.28** (checksum `eddd3ca559203180a307f12d114c268abf583f59b03cb906fd0b3ff8646c1147`). Se inspeccionó el código descargado de esa versión en `reqwest-0.12.28/src/async_impl/client.rs`: líneas 2637–2641 crean `read_timeout_fut` al construir la petición pendiente; líneas 3053–3058 lo consultan antes de resolver `in_flight`. Mientras se esperan las primeras cabeceras, los bytes salientes del PUT no reinician ese temporizador. Por ello, `read_timeout(60s)` podía cortar una subida que seguía activa al cumplirse 60 segundos.

El receptor existente ejecuta `file.flush().await` y `file.sync_all().await` en `apps/windows/core/src/server.rs:528` antes de `finish_stream` y antes de construir la respuesta 200 del PUT. El emisor debe permitir esa espera después del cuerpo, sin incluir toda la duración del envío dentro de ella.

Se reemplazó el temporizador de lectura global por límites explícitos del cliente PC:

- conexión/TLS: 15 s;
- operación JSON/control completa: 15 s, incluyendo cabeceras y cuerpo;
- inactividad de emisión o lectura del archivo: 60 s, renovada al entregar cada bloque;
- primeras cabeceras del PUT después del último bloque: 60 s;
- lectura del JSON del PUT una vez recibidas las cabeceras: 15 s.

Un canal `watch` conserva la última actividad sin cola creciente. El último bloque marca el cambio a espera de respuesta; no depende de que Hyper vuelva a consultar el EOF después de `Content-Length`. Un archivo vacío comienza directamente en esa fase. El cierre del canal conserva el último plazo. El emisor mantiene memoria acotada por bloques de 64 KiB.

No se modificaron el wire, Android ni el receptor. Se conservan pin exacto, WebPKI/hostname/vigencia/firmas TLS, ausencia de proxy/redirecciones/reintentos automáticos, máximo JSON de 16 KiB, SHA-256, tamaños, stamps y comprobaciones de cambios de origen. No se repiten creación, inicio, PUT ni complete para resolver una respuesta perdida.

## Interfaz local para recuperación

`PcProgress` añade `pub verified_files: usize`. Empieza en cero, se conserva en todos los eventos y aumenta únicamente cuando el emisor confirma `Completed` y SHA-256 del archivo. Se emite inmediatamente otro evento `awaiting_verification` con el contador actualizado por cada archivo, incluidos los de cero bytes. `completed` conserva el significado de fin de toda la selección; los nombres existentes de `state` siguen iguales.

Con `confirmation_uncertain`, el contador queda en los archivos previamente confirmados. La UI puede tratar el siguiente archivo pendiente como incierto y pedir revisar el destino; no se añade otro índice. El inicializador del shell debe añadir `verified_files: 0` en la integración, fuera de los archivos asignados a esta tarea.

## Verificación

Plazos privados parametrizados para las pruebas, sin nueva opción pública ni espera de un minuto:

- TLS real: cuerpo activo durante más de 500 ms con espera de respuesta de 100 ms; completa sin cortarse.
- TLS real: receptor que deja de leer; vence la inactividad, no se envía complete y se intenta cancelar.
- TLS real: retraso de cabeceras tras cuerpo normal o vacío; vence el plazo de respuesta antes del plazo de inactividad.
- TLS real: cancelación durante la espera de respuesta del PUT.
- TLS real: pérdida de complete y consulta todavía no concluyente; `confirmation_uncertain`, cero incrementos y ningún reenvío/cancelación del archivo incierto.
- Receptor real: progreso y confirmación monotónica de lote con archivo vacío; conserva la confirmación previa mientras se verifica el siguiente.
- Regresiones existentes: pin incorrecto, vigencia/hostname, cambio de fuente, carpetas, cancelación, respuesta de complete reconciliada y efectos intentados una sola vez.

Comandos desde el worktree, con `RUSTUP_HOME=/workspace/toolchains/rustup`, `CARGO_HOME=/workspace/toolchains/cargo`, `PATH=/workspace/toolchains/cargo/bin:$PATH` y `CARGO_TARGET_DIR=/workspace/toolchains/core-target`:

```sh
cargo fmt --manifest-path apps/windows/core/Cargo.toml -- --check
rustfmt --edition 2024 --check apps/windows/core/tests/support/pc_deadlines.rs
cargo test --locked --manifest-path apps/windows/core/Cargo.toml
cargo clippy --locked --manifest-path apps/windows/core/Cargo.toml --all-targets -- -D warnings
```

Resultado: **57 pruebas aprobadas**, cero fallos (13 unitarias, 2 fixtures, 8 del cliente PC y 34 de transferencia TLS). La suite TLS completa finalizó en 46,14 s. `cargo fmt --check`, `rustfmt --check` y `git diff --check` sin diferencias. Clippy de todos los targets con `-D warnings` aprobado. Tras ajustar el punto de actualización de actividad al retorno del bloque, se repitieron las 6 pruebas unitarias del cliente y las 8 pruebas de integración PC: todas aprobadas.

Pruebas ejecutadas en Linux con TLS en loopback. No constituyen ejecución de la aplicación en Windows, interoperabilidad en hardware, medición LAN ni prueba de rendimiento. Los límites de 60 s posteriores al cuerpo siguen acotando una sincronización de disco lenta; un retraso mayor falla de forma explícita, sin publicar automáticamente ni repetir los bytes.

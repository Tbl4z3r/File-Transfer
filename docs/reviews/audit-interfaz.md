# Auditoría de interfaz y recuperación PC

Base: `6605514`. Rama: `task/audit-interfaz`.

La pantalla usa «Activar conexión local» y deja «Mostrar QR» como acción explícita. «Copiar código para otro PC», junto a Recibir, abre una ventana temporal de vinculación y codifica su descriptor FT1 sin generar QR; limpia el descriptor y el campo tras copiar. Si el portapapeles está bloqueado, permite seleccionar el código y lo limpia al cerrar, caducar, cambiar/cerrar la sesión o salir. Copiar no activa recepción ni acepta archivos.

El selector principal distingue móviles de PC vinculados y permite usar Elegir archivos/Elegir carpeta con PC. Mantiene la cola común con destino explícito, el panel de descubrimiento no confiable, la alternativa manual y la vinculación por código obtenido del receptor. Los peers entrantes `is_desktop` conservan nombre/revocación y nunca se usan como destinos Android.

El reintento PC conserva en memoria la selección inicial, sus stamps, directorios y rutas relativas. Asocia las observaciones al ID de operación y sesión. Solo `verified_files` confirma el prefijo, con resultados monotónicos incluso si un snapshot reduce el contador. `index` sigue siendo presentación 1-based, nunca evidencia de entrega. El primer pendiente de `confirmation_uncertain` exige revisión explícita para volver a ofrecerlo; el resto pendiente puede ofrecerse por separado. El incierto excluido permanece revisable tras finalizar ese subconjunto. Los verificados nunca se reenvían. Una sesión perdida convierte los pendientes de la operación en inciertos.

Antes de reofrecer se filtran fuentes con `available_retry_sources` y se valida la selección de carpetas con `validate_folder_selection`. Los directorios se conservan y se explica que el receptor creará una raíz nueva. No hay reenvío automático. `transfer-recovery.ts` contiene helpers pequeños de stamps, selección de pendientes, clasificación PC y serialización de cola; la persistencia usa una lista explícita de metadatos, sin credenciales ni códigos.

## Verificación ejecutada

- `npm ci --cache /workspace/toolchains/npm-cache --offline`: correcto.
- `npm run test:ui`: compilación TypeScript + build web y **105/105 pruebas correctas**. Conserva las 93 regresiones previas; dos expectativas de apertura automática QR se adaptan al nuevo comportamiento solicitado y mantienen la verificación de acción explícita/fallo de vinculación.
- Las 12 pruebas añadidas cubren copia directa y limpieza, fallback del portapapeles, selección común y tipado PC/móvil, destino original durante el selector, progreso monotónico, respuesta incierta obsoleta, exclusión y revisión posterior de inciertos, carpetas y stamps, fuentes modificadas, cambio de sesión, carpeta vacía, cancelación/ID de operación y serialización sin campos de credenciales.
- `git diff --check`: correcto.

## Dependencia y límites

Depende del campo IPC nativo obligatorio `PcTransfer.verified_files: number` acordado con transporte; el transporte reconcilia GET cuando puede antes de declarar confirmación incierta. No se modificaron Rust ni protocolo en esta rama.

Estas pruebas usan DOM/IPC simulado en Linux. No acreditan ejecución en Windows/WebView2, portapapeles real, mDNS, TLS/red, rendimiento ni interoperabilidad en hardware. La selección de la operación activa se conserva en memoria: no implementa reanudación tras reiniciar ni recuperación de bytes. La cola de selecciones aún no ofrecidas sigue persistiendo metadatos y exige destino/revisión al restaurar.

Prueba pendiente en dos PC: activar conexión sin QR automático; copiar código y vincular; autorizar archivos y carpetas; interrumpir después de un archivo verificado; comprobar que Reintentar omite ese archivo y conserva rutas/raíz nueva; revisar explícitamente el destino ante confirmación incierta. Repetir móvil↔PC con QR explícito y verificar cancelación y revocación.

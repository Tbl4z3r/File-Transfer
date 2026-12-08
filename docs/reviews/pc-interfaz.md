# PC-INTERFAZ — PC en la red

Rama `task/pc-interfaz`, base `d10f964`. Implementación del memo IPC del orquestador; pendiente de revisión e integración.

## Comportamiento

- Acceso «PC en la red» desde home. Panel modal con equipos detectados, vínculo manual FT1, vínculos comprobados por HTTPS, selección explícita del receptor y envío de archivos múltiples o carpeta, incluidas carpetas vacías.
- Los anuncios se muestran como pistas no autenticadas. Elegir uno incluye exclusivamente ID/IPv4/puerto en `expected` de `pair_pc`; modo manual omite ese campo. El nombre del vínculo procede de la respuesta nativa. No se autoelige otro PC si desaparece el seleccionado.
- La cola existente acepta destinos discriminados `kind: "pc"` de `pc.linked`. Se exige pulsar Enviar selección; nunca se autoenvía a un PC al soltar archivos. Se conservan rutas, metadatos y directorios para `send_pc`. La selección deja la cola cuando el nativo reserva la operación; fallos inciertos conservan una selección marcada para revisión explícita.
- Estados, archivo actual, avance accesible, contador 1-based, cancelar y olvidar usan las operaciones IPC propias de PC. El estado resumido aparece en home. No hay reintento automático; la incertidumbre explica que hay que comprobar la carpeta del receptor antes de volver a enviar.
- Los pickers capturan sesión/destino y comprueban la sesión después de resolver. Si cambia, dejan los archivos en espera sin destino. La reserva captura sesión y operación: cancelar antes de recibir el ID se aplica a ese ID cuando llega. Una respuesta tardía de otra sesión se cancela con su sesión original y nunca toca un envío nuevo.
- Los `is_desktop` siguen visibles con etiqueta PC en recepción, nombres y revocación, pero se excluyen de todos los destinos Android: selector principal, cola, drop automático, continuación entre archivos y reintentos. Se invalidan autoofertas si un peer deja de ser Android.
- El código FT1 se limpia al enviarlo, cerrar el panel, cambiar sesión y abandonar la página; nunca se guarda en localStorage. Los textos y nombres usan nodos/textContent. Mostrar QR explica también Copiar código para otro PC.
- Snapshots antiguos sin `pc` siguen funcionando y permiten mostrar la alternativa manual sin romper Android.

## Archivos

`apps/windows/src/main.ts`, `index.html`, `style.css` y `apps/windows/scripts/desktop-ui.test.mjs`. Sin cambios en core, Rust, IPC compartido ni dependencias.

## Validación

En Linux:

```bash
npm --prefix apps/windows ci --cache /workspace/toolchains/npm-cache
npm --prefix apps/windows run test:ui
```

Build TypeScript y 93 pruebas UI/QR aprobadas (78 existentes y 15 nuevas). Las dos aserciones antiguas del aviso de incertidumbre pasan a usar «destino», porque ahora la cola admite móviles y PCs.

Las nuevas pruebas cubren vínculo FT1 manual y con anuncio, limpieza de códigos, nombres no interpretados como HTML, destinatario explícito, archivos múltiples/carpeta vacía, primera posición de lote de dos archivos, avance, cola PC sin autoenvío, exclusión desktop de selectores/drop/autoofertas/reintentos Android, conservación en recepción/revocación, cambio de sesión durante picker y vínculo, cancelación anterior a la reserva y aislamiento de operaciones/sesiones, incertidumbre sin reenvío y olvidar.

`git diff --check` aprobado. No se ejecutó WebView/Tauri en Windows ni una transferencia Windows↔Windows real. El harness valida DOM/IPC simulado y regresiones, no la apariencia visual ni el transporte nativo. El orquestador conserva la integración nativa y sus pruebas.

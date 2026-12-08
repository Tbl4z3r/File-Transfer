# Tablero

Estados: pendiente → lista → en curso → en revisión → cambios solicitados / aprobada → integrada.

| ID | Objetivo | Responsable | Estado | Dependencia |
|---|---|---|---|---|
| H0-ARCH | Aprobar arquitectura y contrato mínimo | Astra | integrada | Alcance |
| H0-COMPAT | Comprobar versiones oficiales y herramientas | Sol | integrada | Alcance |
| H1-WINDOWS | Servicio TLS y cliente Windows | Sol + cierre Luna | integrada en prueba; hardware pendiente | H0-ARCH, H0-COMPAT |
| H1-ANDROID | Cliente Android y flujo manual | Terra + cierre Luna | integrada en prueba; APK y pruebas JVM verificadas | H0-ARCH, H0-COMPAT |
| H1-INTEGRATION | Revisar, validar y documentar transferencia | GPT-6.2 | prueba básica en Redmi y J4+ reportada por el usuario | Ambas implementaciones |
| ANDROID-RX | Corregir publicación Android, carpeta SAF y diagnósticos | Sol + Luna | integrada en prueba; repetir en móvil | Prueba Redmi Note 14 5G |
| H2-QR | Conectar con QR sin copiar JSON para probar J4+ | Sol / Terra | integrada en prueba; lectura confirmada por el usuario | Descriptor v1 existente |
| UI-PALETA | Esencial en Android y Enfoque en Windows con paleta azul | GPT-6.2 y dos implementadores Sol | en prueba; confirmar en dispositivos | Flujos de QR y transferencia |
| PUERTO-LOTES | Puerto automático en Windows y selección múltiple en ambos clientes | GPT-6.2 y dos implementadores Sol | en prueba; confirmar en dispositivos | Sesión TLS y transferencias v1 |
| DETALLE-LOTE-PC | Aceptar un lote en Windows, revisar estados y usar ventana compacta | GPT-6.2 | en prueba; confirmar en dispositivos | Manifiesto autenticado de subida y colas |
| SESION-BANDEJA | Retirar vínculos al cerrar y mostrar ofertas de Windows con detalle en Android | GPT-6.2 | en prueba; confirmar en dispositivos | QR y manifiestos de lote |
| ARRANQUE-DISEÑO | Selección automática de IPv4, fondo atenuado y acceso por archivo en Android | GPT-6.2 y dos implementadores Sol | en prueba | Lotes verificados en ambos sentidos por el usuario |
| REINTENTOS | Recuperar selecciones pendientes tras un corte, usar unidades decimales y paleta petróleo y menta | GPT-6.2 y dos implementadores Sol | en prueba | Lotes y vinculación por sesión |
| SEGUNDO-PLANO-AJUSTES | Mantener transferencias Android activas al cambiar de app, simplificar el vínculo manual y diseñar iconos | GPT-6.2 y dos implementadores Sol | en prueba | Vinculación TLS y lotes |
| COLA-ANDROID | Compartir desde Android, conservar selecciones y mostrar avance en la notificación | GPT-6.1 Sol | en prueba | Transferencias en segundo plano y lotes |
| COLA-WINDOWS | Arrastrar desde el Explorador, conservar selecciones y mostrar avance en la barra de tareas | GPT-6.1 Sol | en prueba | Vínculo por sesión y lotes |
| CARPETAS-V1 | Detallar, autorizar y conservar la estructura de las carpetas en ambos sentidos | GPT-6.2 y dos implementadores Sol | en prueba | Colas y manifiestos de lote |
| COLAS-CARPETAS-REVISIÓN | Verificar destinatario, consentimiento, compatibilidad, rutas y progreso | GPT-6.1 Terra y GPT-6.2 | integrada; hardware pendiente | Implementación de ambas aplicaciones |
| PC-DESCUBRIMIENTO | Buscar y anunciar receptores Windows por mDNS/DNS-SD | GPT-6.1 Sol | integrada | Sesión local y contrato PC a PC |
| PC-TRANSPORTE | Vincular por código verificado y enviar archivos, lotes y carpetas por HTTPS | GPT-6.1 Sol | integrada | Contrato PC a PC y subida v1 |
| PC-INTERFAZ | Listar PC de la red, vincular, enviar, cancelar y mostrar avance | GPT-6.1 Sol y GPT-6.2 | integrada | Descubrimiento y contrato de IPC |
| PC-INTEGRACIÓN | Revisar seguridad, ciclo de sesión y compatibilidad y compilar Windows | GPT-6.2 y GPT-5.6 Luna | en prueba; hardware pendiente | Descubrimiento, transporte e interfaz |
| H2–H5 | Descubrimiento, uso cotidiano, recuperación y distribución | por asignar | pendiente | H1 validado |

La revisión del autor no equivale a aprobación. Las verificaciones en dispositivos físicos y mediciones de la LAN requieren acceso real al Windows y al J4+.

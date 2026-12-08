# Transporte HTTPS entre PC

Un subagente GPT-6.1 Sol implementó el cliente Rust. GPT-5.6 Luna revisó las transiciones y GPT-6.2 Sol completó la validación e integración de la tarea.

- El cliente utiliza TLS con pin SHA-256 del certificado DER, validación de hostname, vigencia y firmas. La conexión no usa proxies ni redirecciones. El receptor exige su token temporal y autorización explícita para cada oferta.
- Se reutilizan subida, lotes, carpetas y verificación v1. Los archivos se leen en bloques, se verifica el sello de la fuente y se conserva la política de nombres del receptor. El vínculo de escritorio se distingue en la instantánea local y evita ofertas dirigidas al flujo Android.
- La cancelación espera el resultado de la creación para cancelar el ID obtenido. Si se pierde la confirmación de publicación, se consulta el estado autenticado y se evita repetir el envío. La renovación de actividad usa la consulta autenticada de capacidad de carpetas existente.
- En Linux pasaron 52 pruebas del núcleo, incluidas ocho de transporte entre PC. Cubren consentimiento, integridad, pin, nombre y vigencia del certificado, lotes, carpetas, cancelación, fuentes modificadas, confirmaciones perdidas y revocación. Clippy con advertencias tratadas como errores también pasó.
- Pendiente verificar en dos equipos Windows físicos.

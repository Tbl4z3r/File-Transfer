# Integración de PC a PC

GPT-6.2 Sol diseñó el contrato, coordinó la integración de Windows y verificó el candidato. Dos subagentes GPT-6.1 Sol trabajaron en descubrimiento, transporte e interfaz. GPT-5.6 Luna revisó la identidad, la cancelación y la compatibilidad con Android.

- [Contrato PC a PC](../../protocol/PC-TO-PC.md)
- [Descubrimiento mDNS](pc-descubrimiento.md)
- [Transporte HTTPS](pc-transporte.md)
- [Interfaz de Windows](pc-interfaz.md)

## Evidencia

- El núcleo pasó 52 pruebas en Linux y clippy con advertencias tratadas como errores. La prueba TLS de 16 MiB confirma que siguen funcionando las subidas y descargas v1. Los escenarios entre PC incluyen lotes, carpetas, pin incorrecto, revocación, cancelación y pérdida de respuestas.
- Las pruebas de escritorio sin WebView ejecutaron nueve casos de validación de código, subred y descubrimiento. Los dos casos de multicast real comprobaron anuncio, retirada y caducidad en Linux.
- Pasaron 93 pruebas de interfaz y QR, incluidas 15 nuevas para selección del receptor, cola, vinculación y cancelación. También pasaron las dos pruebas del cálculo de progreso de la barra de tareas.
- La versión de prueba es Windows 0.1.10. Faltan el emparejamiento y la transferencia en una LAN con dos PC Windows físicos. La guía incluye los pasos y la opción manual para redes que bloquean mDNS. [Guía de prueba](../TRY-PRUEBA.md).

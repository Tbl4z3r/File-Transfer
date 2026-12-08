# Transferencias locales entre PC

El emisor actúa como cliente HTTPS y el receptor usa el servidor v1 existente. El sentido se puede invertir vinculando el otro PC como destino. Cada vínculo permite iniciar solicitudes en un sentido y dura mientras la sesión siga abierta. Android conserva su flujo existente.

## Descubrimiento

Con la sesión visible activa, Windows busca `_filetransfer._tcp.local.` por DNS-SD/mDNS. Anuncia el servicio únicamente mientras **Recibir** está activado. El anuncio lleva el IPv4 y puerto real del listener, el identificador de servidor como TXT `id`, el nombre visible como TXT `name` y `v=1`. La instancia es única por dispositivo. Se ignoran anuncios propios, datos inválidos y registros retirados o caducados. No se escanea la subred.

El anuncio sirve para elegir un PC y se trata como dato no autenticado. No incluye certificados, huellas ni códigos. El modo manual sigue disponible si la red bloquea multicast.

## Vínculo

En el receptor, el usuario activa **Recibir** y usa **Copiar código para otro PC**. En el emisor, pega ese código FT1 en **PC en la red**. Si eligió un anuncio primero, se comprueban identificador, IPv4 y puerto contra el código. Ambos modos comprueban que el destino esté en la subred del adaptador con el que se inició la sesión. El código debe obtenerse directamente del receptor o por un canal de confianza. El nombre del receptor autenticado se toma de la respuesta HTTPS.

Antes de enviar el token, el cliente verifica el SHA-256 del certificado DER exacto, el hostname, las firmas TLS y la vigencia según v1. La solicitud `POST /v1/pair` incluye `X-FT-Desktop: v1`. El servidor marca ese vínculo como `is_desktop` en su instantánea local para mostrar el remitente y evitar ofrecerle descargas del flujo Android. La cabecera no concede privilegios y las credenciales quedan en memoria. La aplicación renueva la actividad con consultas autenticadas a `/v1/folder-support` mientras el vínculo exista y solicita la desconexión al cerrar u olvidar.

## Envío

Se reutilizan las subidas v1, los lotes con una sola autorización y el manifiesto de [carpetas](FOLDER-BATCHES.md). El receptor ve nombre, tamaño y ruta relativa, decide si acepta y elige su carpeta como en el flujo Android. Cada archivo se transmite con memoria acotada y se verifica con SHA-256 antes de publicarlo. Se muestra avance en el emisor y el receptor. Cancelar detiene el stream y reutiliza la cancelación de la transferencia o el lote. Una confirmación incierta exige revisar el destino antes de volver a enviar.

El emisor distingue los plazos de conexión y control, la inactividad del PUT y la espera de respuesta tras ceder su último bloque. La interfaz conserva en memoria el resultado confirmado de cada archivo de la selección. Un nuevo envío por reintento contiene solo archivos pendientes verificados como elegibles por su sello de origen. Para carpetas, se crea otra raíz con sus rutas relativas.

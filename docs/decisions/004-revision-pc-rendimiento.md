# Revisión de transporte y recuperación de PC a PC

La revisión parte de Windows 0.1.10 en `6605514`. El candidato se integra en `task/revision-pc-rendimiento`. La validación remota se ejecuta en esa rama.

| Tarea | Propiedad | Criterio de aceptación |
| --- | --- | --- |
| Transporte | Cliente PC Rust y sus pruebas | Separar conexión, control, inactividad y respuesta tras el cuerpo. Probar envío activo, bloqueo, cancelación y confirmación perdida. |
| Interfaz | Frontend Windows y pruebas de interfaz | Conexión local explícita, destino común, copia de código y reintento que excluye archivos verificados. |
| Medición | Harness reproducible y método para hardware | Tres repeticiones con archivo grande, 64 archivos y ZIP sin compresión. Registrar los tiempos, CPU y comprobación de hashes. |
| Candidato | Herramienta de empaque, CI de Windows y guía | Producir un ZIP x64 identificado por versión y commit. Verificar SHA-256 y conservar historial privado bajo promoción explícita. |

## Plazos y recuperación

En Reqwest 0.12.28, el plazo de lectura se inicia al construir la solicitud pendiente y se comprueba antes de que lleguen las primeras cabeceras. El servidor v1 envía el resultado del PUT después de recibir los bytes, sincronizar el temporal y calcular el hash. La conexión y las operaciones JSON conservan límites propios. El PUT aplica un plazo de inactividad mientras el cuerpo emite bytes y otro para esperar la respuesta después del último bloque.

La instantánea local informa el número acumulado de archivos confirmados. El cliente incrementa el contador al verificar el estado autenticado y el SHA-256 de cada archivo. El frontend usa este contador y el ID de operación para excluir confirmados al volver a ofrecer una selección. Una confirmación incierta requiere comprobar el destino antes de incluir ese archivo. En carpetas, los pendientes conservan sus rutas relativas en una raíz nueva. El contrato remoto v1 y el cliente Android conservan su formato.

## Decisiones de rendimiento

La medición de escritorio usa el cliente y servidor reales. Linux loopback mide el coste de protocolo y de disco local. Una prueba en LAN física debe medir ambos equipos, Wi-Fi o Ethernet, destino y etapa de verificación. Las pruebas y los hashes se mantienen activos. Los cambios de protocolo para agrupar carpetas, la reanudación por byte y ajustes de progreso requieren evidencia adicional.

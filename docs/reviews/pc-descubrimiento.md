# PC-DESCUBRIMIENTO — módulo mDNS de sesión

Rama `task/pc-descubrimiento`, base `d10f964`; contrato leído en `c41f555:protocol/PC-TO-PC.md`. Pendiente de revisión e integración del orquestador.

## Entrega e integración

- `pc_discovery.rs`: `PcDiscovery::open(&SessionInfo, &str) -> Result<Self, String>`, `set_advertising(&mut self, bool) -> Result<(), String>` y `peers(&mut self) -> Vec<DiscoveredPc>`. `DiscoveredPc` es `Clone + Serialize` y contiene `server_device_id`, `name`, `host` IPv4 y `port`.
- Crear al abrir la sesión visible, conservar bajo el mutex del estado y llamar `peers` al producir snapshots. El drenaje usa `try_recv`, con hasta 1.024 eventos por snapshot y 128 instancias en cache. Destruir al cerrar/cambiar sesión. Ninguna espera de red, recv bloqueante ni join bajo el lock de la UI.
- Browse activo desde `open`; anuncio solo tras `set_advertising(true)`. La UI debe actualizarlo al cambiar Recibir. Las operaciones retornan cuando se encola el comando; los errores se propagan y permiten reintentar. `Drop` pide shutdown del daemon, que envía goodbyes y detiene browse. Si su cola está saturada, la petición de cierre se reintenta en un hilo de limpieza.
- Instancia/hostname derivados del UUID persistente, TXT exclusivamente `id`, `name`, `v=1`. Endpoint exacto del listener; sin certificados, huellas, códigos ni tokens. UUID v4 canónico y nombre usan validadores v1 del core. El límite adicional de 250 bytes del nombre evita superar los 255 bytes de una cadena TXT incluyendo `name=`.
- Membresías mDNS y anuncio limitados a la NIC IPv4 del listener. Ethernet/Wi-Fi del mismo segmento pueden descubrirse; no se anuncia el listener sobre otras NIC. Sin autoasignación de direcciones adicionales ni escaneo de subred.
- Reemplazos inválidos invalidan la entrada anterior; se ignoran autoanuncios. UUID duplicados se muestran una vez. Bajas y TTL se invalidan con `ServiceRemoved` del daemon. Si el canal bounded se desconecta por overflow, se limpia el cache y se reanuda browse. Los datos siguen siendo no autenticados: antes de conectar hay que comprobarlos contra FT1 por el flujo de vínculo.
- TTL de PTR/TXT y SRV/A fijado a 30 s. La caducidad usa el reloj/cache DNS de mdns-sd, conservando los anuncios sanos que se refrescan. No hay un timeout artificial desde la última notificación de cambio.
- `mdns-sd = =0.22.1`, sin features por defecto (sin runtime async ni logging). MSRV declarado 1.71, compatible con Rust 1.100 del proyecto; licencia Apache-2.0 o MIT. Cargo.lock conserva todas las versiones existentes y agrega cinco paquetes: mdns-sd, flume, if-addrs, socket-pktinfo y spin. Usa las APIs de sockets Windows de sus dependencias; no requiere instalar Bonjour.

No se modificaron main, TypeScript, core ni el contrato. El integrador debe declarar `mod pc_discovery` en main y conectar su ciclo de vida; el módulo aislado aún no participa del ejecutable.

## Verificación reproducible

Para probar sin GTK/WebKit/Tauri, se creó un harness temporal que importa el módulo real y depende del core real. Desde la raíz de este checkout:

```bash
mkdir -p /tmp/pc-discovery-harness/src
cat > /tmp/pc-discovery-harness/Cargo.toml <<EOF_HARNESS
[package]
name = "pc-discovery-harness"
version = "0.0.0"
edition = "2024"
[dependencies]
file-transfer-core = { path = "$PWD/apps/windows/core" }
mdns-sd = { version = "=0.22.1", default-features = false }
serde = { version = "=1.0.229", features = ["derive"] }
EOF_HARNESS
printf '#[path = "%s/apps/windows/src-tauri/src/pc_discovery.rs"]\npub mod pc_discovery;\n' "$PWD" > /tmp/pc-discovery-harness/src/lib.rs
cp apps/windows/src-tauri/Cargo.lock /tmp/pc-discovery-harness/Cargo.lock
cargo test --manifest-path /tmp/pc-discovery-harness/Cargo.toml
cargo clippy --manifest-path /tmp/pc-discovery-harness/Cargo.toml --all-targets -- -D warnings
```

El harness conserva las versiones del lock original al resolver su paquete raíz. Tras integrar el módulo en main, los mismos tests estarán disponibles con `cargo test` del ejecutable en Windows.

Resultados Linux con Rust 1.100.0:

- 6 tests offline aprobados; validación de UUID/nombre/UTF-8/versión/endpoint, autoanuncios, reemplazos y bajas/caducidad, overflow/desconexión, cache bounded/deduplicación, toggles idempotentes, errores/reintentos y cierre.
- `cargo clippy --all-targets -- -D warnings`: aprobado.
- `rustfmt` y `git diff --check`: aprobados.
- Smoke real con `FT_MDNS_SMOKE_IPV4=172.26.91.241 cargo test --manifest-path /tmp/pc-discovery-harness/Cargo.toml real_mdns_browse -- --ignored --nocapture`: aprobado en 3,13 s. Dos daemons sobre una NIC Linux comprobaron browse, anuncio, IPv4/puerto/nombre, autoanuncio ignorado, retirada, reanuncio y retirada por Drop.

- Smoke real TTL abrupto (`real_mdns_abrupt_exit_expires`): aprobado en 30,85 s; el peer desapareció 30,02 s después de terminar el anunciador sin goodbye.

Los smokes reales son `#[ignore]`; CI no necesita multicast. Para repetirlos, definir `FT_MDNS_SMOKE_IPV4` con una IPv4 local del entorno. `real_mdns_abrupt_exit_expires` lanza un anunciador hijo, lo termina sin Drop/goodbye y espera la caducidad DNS real de 30 s.

## Límites

No se ejecutó Tauri, compilación Windows, dos PCs Windows físicos, prueba Android ni medición de rendimiento LAN. El smoke local no sustituye la prueba Windows↔Windows ni la revisión del firewall/red de invitados. Si multicast falla, sigue siendo necesaria la alternativa manual FT1 existente.

La cache y el canal de aplicación están acotados; el cache DNS interno lo administra mdns-sd. La disponibilidad mDNS es una pista temporal y no confirma la identidad ni que HTTPS siga accesible. Si cambia la interfaz/IP del listener, recrear la sesión y este objeto.

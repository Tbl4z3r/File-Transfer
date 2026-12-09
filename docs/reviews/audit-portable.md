# Compilar y recuperar el portable Windows x64

El candidato incluye `File-Transfer.exe` y `manifest.json` dentro del ZIP. El manifiesto guarda la versión, el commit completo del checkout limpio y el SHA-256 del ejecutable. El archivo `.zip.sha256` verifica el contenedor. El nombre versionado distingue candidatos del mismo número de versión.

## Desde Actions

- Para el candidato abre **Actions → CI → Run workflow**, elige **task/revision-pc-rendimiento** y ejecuta el flujo. En esa ejecución descarga **windows-portable-candidate-x64**. Extrae el envoltorio de Actions para obtener el ZIP versionado y su `.zip.sha256`.
- Para recuperar la rama anterior abre **Actions → CI → Run workflow**, elige **prueba** y ejecuta el flujo. Descarga **windows-development-x64** de esa ejecución y extráelo en una carpeta aparte.
- El portable requiere Windows x64 y [WebView2 Evergreen](https://developer.microsoft.com/en-us/microsoft-edge/webview2/#download) para ejecutarse. Abre el ejecutable tras extraer el ZIP. Guarda el paquete descargado y su hash en tu carpeta privada antes de que caduque el artefacto de Actions.

## Construir y verificar

Desde el repositorio limpio en Windows x64, con Python 3, Node/npm, Rust 1.100.0 y las herramientas C++ de MSVC instaladas, usa PowerShell. Cambia las rutas del ejemplo por las de tu carpeta privada.

```powershell
python scripts/windows/portable.py build --output "D:\FileTransfer\candidatos"
python scripts/windows/portable.py verify "D:\FileTransfer\candidatos\File-Transfer-0.1.10-windows-x64-<sha12>.zip"
```

También puedes comparar la salida de `Get-FileHash -Algorithm SHA256 <ruta-al-zip>` con el hash publicado para el candidato. Conserva el ZIP y la hoja `.sha256` con sus nombres originales para usar `verify`.

El job Windows compara con `--measure-warm` dos ejecuciones del mismo comando Tauri release en el mismo runner. La primera compila el target release x64 y la segunda reutiliza sus artefactos locales. Ambas cifras incluyen el comando Tauri y la preparación del frontend. Los tests previos ya pueden haber descargado dependencias y compilado en debug. No se añade caché remota.

## Promoción expresa y recuperación privada

Después de validar físicamente un candidato, promuévelo por decisión propia desde el checkout que contiene la herramienta:

```powershell
python scripts/windows/portable.py promote "D:\FileTransfer\candidatos\File-Transfer-0.1.10-windows-x64-<sha12>.zip" --directory "D:\FileTransfer\validados"
```

Usa un directorio dedicado vacío la primera vez. La herramienta comprueba el ZIP, el sidecar, el manifiesto y el ledger antes de rotar. Mantiene `latest.zip` y hasta dos copias anteriores con sus hashes. Conserva los candidatos originales. Si se interrumpe la sustitución del directorio, la versión anterior puede quedar en `.portable-stage-*/previous` junto al destino. Comprueba el ledger y los hashes antes de devolver ese directorio a su nombre original. La versión revisada se publica únicamente como artefacto temporal de la rama de revisión.

## Evidencia local

Las pruebas Python usan ejecutables PE sintéticos y directorios temporales. Verifican arquitectura y hashes, nombre versionado, checkout, rechazo de archivos ajenos, rotación y restauración tras un fallo al instalar el directorio. La compilación del ejecutable real se realiza en el trabajo Windows de CI.

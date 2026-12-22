# Publicar Session Scheduler para Windows x64 y macOS arm64

## Preparación del propietario

1. Crea un ruleset para etiquetas `v*`: limita creación, actualización y borrado a responsables de releases. Etiqueta sólo commits revisados. Protege los cambios a workflows y al código de firma.
2. Crea el entorno de GitHub Actions `windows-release` con despliegues limitados a **etiquetas** `v*` (ninguna rama), revisores obligatorios y sin omitir aprobaciones. Guarda la semilla únicamente como secreto de este entorno. Comprueba el commit, la etiqueta y el workflow antes de aprobar. El job sólo se ejecuta en push de etiquetas estables, nunca en pull requests. Publica en el mismo repositorio público mediante `github.token` con `contents: write`. Los clientes leen `https://github.com/jerolan/session-scheduler/releases/latest/download/latest.json` sin credenciales.
3. En una terminal privada, fuera de CI, genera una clave una sola vez. Usa un directorio privado fuera del checkout y conserva el archivo en almacenamiento seguro. **No omitas `--out`**: sin él Rune imprime la semilla.

   ```sh
   umask 077
   cargo install --git https://github.com/anomalyco/rune --rev 5366c8c73da0671d6c63e94520ac4b4d0451927b --locked --features manifest-sign --bin rune-update-sign rune-update
   rune-update-sign keygen --out /ruta/privada/scheduler.seed
   gh secret set RUNE_SIGNING_SEED --env windows-release --repo jerolan/session-scheduler < /ruta/privada/scheduler.seed
   ```

4. Guarda únicamente los 64 caracteres de `public_key_hex` en `packaging/update-public-key.hex`, en minúsculas. Incluye ese archivo en el commit de la app que verificará las actualizaciones (#73). La publicación falla si falta o si la semilla no corresponde. El secreto contiene la semilla de 32 bytes codificada en base64. Sólo el paso de firma lo recibe por entorno.

## Publicar

1. Cambia `package.version` del `Cargo.toml` raíz a `X.Y.Z`. Ejecuta `python3 packaging/release_gate.py --sync` desde la raíz con Python 3.11+ para regenerar las versiones de escritorio y de ambos `Cargo.lock`. Revisa y confirma los cambios.
2. Ejecuta `python3 tests/release_gate.py` y `cargo test --locked --manifest-path packaging/release/Cargo.toml`. Las pruebas generan claves efímeras en memoria.
3. Tras la aprobación, crea y sube la etiqueta `vX.Y.Z` del commit revisado. No uses versiones estables para pruebas: cada etiqueta válida aprobada publica un borrador como `latest` después de subir los cinco archivos. Las etiquetas `-test` y `-rc` quedan excluidas. Espera a que termine el workflow antes de iniciar otra publicación. GitHub puede sustituir una ejecución pendiente por otra.
4. Comprueba que se puedan descargar sin autenticar `SessionSchedulerSetup.exe`, `windows-x86_64.tar.zst`, `SessionScheduler.pkg`, `macos-arm64.zip` y `latest.json`. Compara el tamaño en bytes y el SHA-256 de cada archivo de actualización con `release.targets.windows-x86_64` o `release.targets.macos-arm64`.

Cada componente ocupa 16 bits (0–65535). La secuencia es `X × 4294967296 + Y × 65536 + Z`. El orden coincide con el de las versiones estables. El workflow serializa la consulta paginada de todas las releases y la publicación. Rechaza cero, etiquetas desconocidas y cualquier versión menor o igual al máximo, incluidos borradores y reintentos de publicaciones existentes. Una ejecución fallida sin release puede reintentarse. Conserva el historial, no reemplaces assets ni publiques por otra vía. Si queda un borrador incompleto, investiga y publica una versión superior.

## Contrato de verificación

El archivo de Windows contiene la raíz de `target/package` que NSIS incorpora con `File /r`. El instalador genera por separado el acceso directo, el registro y `Uninstall.exe`. La actualización deberá conservar este último.

Usa `app=session-scheduler`, `artifact=desktop`, `channel=stable` y el destino de cada plataforma. Exige ambas firmas. La firma `signature` estándar de Rune cubre los metadatos del destino, incluidos tamaño y SHA-256. Rune 5366c8c omite la URL. `url_signature` firma la concatenación de `session-scheduler-url-v1` en ASCII, un byte cero, `rune_update::trust::target_signing_message(meta)` completo y la URL absoluta UTF-8 sin terminador. Verifica la URL antes de descargar. `GitHubReleasesFeed` descarta el campo adicional al construir el candidato: la app lo comprueba sobre el mismo cuerpo de manifiesto. Consulta `packaging/release/tests/windows.rs` para ver la verificación con las funciones de Rune.

## macOS (Apple Silicon)

La misma etiqueta compila el paquete inicial sin firma de instalador y el ZIP de actualización en `macos-15`. El job de Mac sólo lee el repositorio. El job protegido `windows-release` recibe ambos archivos y firma las dos entradas del mismo `latest.json` con una sola clave y secuencia. Sin clave pública, un build de desarrollo muestra las actualizaciones desactivadas y un build de distribución falla. El feed local sólo existe en builds de prueba de depuración.

1. Si tienes la app antigua en `/Applications`, anota si activaste **Abrir al iniciar sesión**. Si está activo, desactívalo en la copia antigua antes de salir. Cierra la app con **Salir**. Retira la copia antigua (puede requerir permisos de administrador). Conserva `~/Library/Application Support/Session Scheduler`. El instalador nuevo no elimina copias de otros usuarios.
2. Descarga `SessionScheduler.pkg` de la release oficial. Si Gatekeeper bloquea la apertura, ve a **Ajustes del Sistema → Privacidad y seguridad → Abrir de todos modos** y confirma el instalador. Abre `~/Applications/Session Scheduler.app` y, si macOS lo solicita, confirma también esa primera apertura. Comprueba **Ajustes → Abrir al iniciar sesión** y restablece tu preferencia si migraste. El agente usa `BundleProgram` relativo al paquete. Las actualizaciones normales conservan la ruta y la preferencia.
3. Elige **Reiniciar para actualizar** o **Salir**. Ambos esperan a que terminen los turnos. Consulta **Diagnóstico** si falla la actualización. Una actualización normal no debería pedir otra excepción de Gatekeeper.

El ZIP contiene una sola `.app` completa con sello ad hoc. Rune 5366c8c exige `codesign --verify` incluso sin Team ID (`macos/bundle.rs:284–320`, `trust.rs:242–245`). La autenticidad depende de Ed25519. Rune verifica la descarga, extrae con `ditto` y retira la cuarentena de la app y los ejecutables precalentados (`macos/stage.rs:340–373`, `macos/bundle.rs:159–184`). No exige notarización.

Rune prueba escritura en el directorio padre y la app (`macos/bundle.rs:135–157`). Prepara un directorio privado en el perfil, preferentemente en el mismo volumen (`macos/receipt.rs:606–630`, `macos/stage.rs:354–363`). Mueve la app a una ruta hermana, usa `ditto` si cruza volúmenes y realiza el intercambio en el volumen de destino (`tx/macos.rs:93–106,271–325`). No pide elevación. Por eso el instalador sólo ofrece el dominio del usuario.

# Contrato local de OAuth para Rune

El ensayo usa [oidc-provider de panva](https://github.com/panva/node-oidc-provider) 9.16.1 como biblioteca de servidor. Desde la raíz, con Node 24 y OpenSSL en el PATH, ejecuta

```sh
npm ci --ignore-scripts --prefix tests/oidc-provider
npm test --prefix tests/oidc-provider
```

El emisor escucha en HTTPS en loopback. El proceso de prueba confía en su certificado temporal e intercepta la redirección antes de visitar ChatGPT. El cliente simula a ChatGPT y la respuesta del core es ficticia. El ensayo usa el descubrimiento y el ingreso MCP de Rune. No instala un proveedor predeterminado ni aprovisiona un servicio. Para operar hacen falta identidad y consentimiento reales, almacenamiento persistente de autorizaciones, gestión de claves y un dominio HTTPS estable.

La prueba inicia tres procesos del emisor en la misma URL. Tras el primer reinicio compara las claves públicas y comprueba que el acceso sigue activo. Espera al vencimiento, exige un 401 y renueva con el mismo `grant_id` sin otro login. Revoca el token de renovación y exige un 401 inmediato y otro tras el segundo reinicio, ambos antes del vencimiento natural. El último canje debe fallar con `invalid_grant`.

Cada ejecución crea una base SQLite en una carpeta temporal privada del usuario y la elimina al terminar. Contiene las autorizaciones, la procedencia de PKCE y las claves de ensayo sin cifrar. El proceso padre conserva el certificado TLS temporal. Usa solo datos sintéticos y no publiques este emisor. La prueba no reinicia Rune ni verifica entregas en Dot.

## Comprobar una instalación de Windows

Después de instalar las dependencias del ensayo, indica la ruta absoluta de una instalación aislada que incluya `--check-open`. Usa PowerShell desde la raíz del repositorio y ajusta la ruta del ejemplo.

```powershell
$env:RUNE_TEST_INSTALL = 'C:\ensayo\app'
try {
  & "$env:RUNE_TEST_INSTALL\node.exe" --test tests/oidc-provider/contract.js
} finally {
  Remove-Item Env:RUNE_TEST_INSTALL
}
```

Este modo carga el transporte y el llavero del paquete. Crea un perfil temporal, obtiene su cuenta mediante `--entry open` y comprueba que `--check-open` devuelve `credential_required`. Guarda el secreto de ensayo en esa cuenta y exige `callback_stable` antes y después de cada reinicio del emisor. La introspección usa la misma entrada, que se elimina al terminar. Solo los subprocesos de la CLI reciben `NODE_EXTRA_CA_CERTS` con el certificado temporal. El ensayo mantiene cerrado el túnel público.

## Perfil de interoperabilidad

1. Registra previamente un cliente público para ChatGPT con método de token `none`. Su identificador va en `open.clientId`. Permite solo `https://chatgpt.com/connector_platform_oauth_redirect`, anuncia `authorization_response_iss_parameter_supported: true` y devuelve el mismo `iss` incluso al denegar. La [guía de ChatGPT](https://developers.openai.com/plugins/build/auth) también admite registro dinámico (DCR) y documentos de metadatos del cliente (CIMD). El ensayo no los usa. Con cualquiera de ellos fija en Rune el identificador efectivo antes de admitir lecturas.
2. Publica los metadatos RFC 8414 en `/.well-known/oauth-authorization-server` seguido de la ruta del emisor. Usa el valor exacto de `open.issuer`, respuesta `code`, concesiones `authorization_code` y `refresh_token`, y endpoints HTTPS de autorización, token, revocación e introspección. Exige PKCE S256 y valida el verificador al canjear. Según el [contrato MCP](https://modelcontextprotocol.io/specification/latest/basic/authorization), envía como `resource` en autorización y canje la URL HTTPS completa, incluido `/mcp`.
3. Registra aparte `open.introspectionClient` con autenticación Basic. Rune envía el token por POST al endpoint de introspección del mismo origen que el emisor. Rechaza redirecciones y no tiene alternativa mediante JWKS. Devuelve los siguientes campos para un acceso válido.

| Campo | Condición |
| --- | --- |
| `active`, `token_type` | Booleano verdadero y Bearer |
| `iss`, `sub`, `client_id` | Coincidencia exacta con `issuer`, `subject` y `clientId` del perfil |
| `aud` | URL del recurso como cadena o entre las audiencias de una lista |
| `scope` | Cadena con `mcp` entre los permisos separados por espacios |
| `exp`, `nbf` | Segundos Unix enteros seguros, vencimiento futuro e inicio opcional ya alcanzado |
| `code_challenge_method`, `grant_id` | Extensiones de Rune. S256 comprobado y cadena no vacía que identifica la autorización y se conserva al renovar |

## Prueba de continuidad con el proveedor elegido

Tras vencer el acceso, comprueba que MCP lo rechaza. Renueva sin iniciar sesión, conserva el recurso y presenta el acceso nuevo a MCP. Rune vuelve a consultar la introspección antes de entregar avisos y vincula la suscripción a la misma autorización. Un inicio de sesión independiente debe recibir otro `grant_id`.

Revoca la autorización completa. Comprueba que el acceso vigente pasa a inactivo, MCP lo rechaza y la renovación falla. Verifica por separado en Dot que cesan también las entregas pendientes. Un HTTP 200 de revocación por sí solo no acredita esos efectos.

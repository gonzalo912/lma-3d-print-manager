# Sistema Web para Gestión y Programación de Trabajos de Manufactura Aditiva (LMA — FIUBA)

## Miembros del equipo

- [Daiana Micaela Aldrey](https://github.com/Daiana-Aldrey-FIUBA)
- [Martin Quilis](https://github.com/QuilisMar)
- [Gonzalo Agustín Olmos](https://github.com/gonzalo912)
- [Camila Nahir Renaudier](https://github.com/Renaudier-Camila)
- [Felipe Martín Santellán](https://github.com/FS-Grimm)

## Resumen

Sistema de gestión de solicitudes de impresión 3D desarrollado por el equipo **Rust Enjoyers** para el **Laboratorio de Manufactura Aditiva (LMA)** de la Facultad de Ingeniería de la Universidad de Buenos Aires (FIUBA), adecuado para su despliegue en la infraestructura institucional operada por **SSTIC**.

Permite registrar solicitudes públicas de impresión con modelos 3D (`.stl` / `.obj`), validarlos geométricamente, laminar automáticamente el G-code con **PrusaSlicer**, planificar y gestionar la agenda de impresoras del laboratorio, despachar notificaciones institucionales por correo electrónico (`lab.ma@fi.uba.ar`) mediante una cola transaccional en **PostgreSQL**, y consultar estadísticas operativas.

> **Aviso importante:** Este es un **proyecto académico de la cátedra 26.2C (FIUBA)** desarrollado por el equipo *Rust Enjoyers* como trabajo práctico final. No está pensado para uso en producción tal cual. Antes de exponerlo en un entorno real, completá las mitigaciones de infraestructura documentadas en la sección **Limitaciones conocidas** (rate limit, cuota y retención de archivos, y protección contra Slowloris en el proxy reverso) y revisá el reporte de auditoría de seguridad.

### Documentación del proyecto

- **[`DEPLOY.md`](./DEPLOY.md)**: Guía operativa paso a paso de instalación, ejecución reproducible en desarrollo local (`docker compose`), despliegue en test/producción sobre **Docker Swarm + Traefik** (`docker stack deploy`) y arquitectura de contenedores separados (`frontend` y `backend`).
- **[`ARQUITECTURA.md`](./ARQUITECTURA.md)**: Documentación técnica del sistema (introducción, estado previo, estado actual, arquitectura por capas y concurrencia, flujo extremo a extremo, decisiones de diseño y versiones exactas de tecnologías).

```
Navegador (WASM / Leptos + reqwest)
       │  HTTP/1.1 (rutas relativas /api/v1/...)
       ▼
Proxy Reverso (Traefik en Swarm / Nginx en dev :8080 / Trunk en dev :3000)
       │  X-Forwarded-For, X-Forwarded-Proto
       ▼
Backend Rust (tiny_http, 4 workers + PrusaSlicer, puerto 8080, UID 10001)
       ├──► PostgreSQL 16 (PgPool + migraciones SQLx + cola Outbox notifications)
       ├──► Volumen persistente (/app/data/files — modelos 3D y G-code)
       └──► Servidor SMTP institucional (lab.ma@fi.uba.ar) / MailHog (:1025 / UI :8025)
```

---

## Índice

1. [Requisitos y ejecución rápida con Docker Compose](#1-requisitos-y-ejecución-rápida-con-docker-compose)
2. [Desarrollo nativo con Cargo y Trunk](#2-desarrollo-nativo-con-cargo-y-trunk)
3. [Tests automatizados (339 tests contra PostgreSQL)](#3-tests-automatizados-339-tests-contra-postgresql)
4. [API HTTP (`/api/v1`)](#4-api-http-apiv1)
5. [Configuración y variables de entorno (`*_FILE`)](#5-configuración-y-variables-de-entorno-_file)
6. [Estructura del proyecto](#6-estructura-del-proyecto)
7. [Estimación de recursos (Almacenamiento y Correos)](#7-estimación-de-recursos-almacenamiento-y-correos)
8. [Problemas frecuentes](#8-problemas-frecuentes)

---

## 1. Requisitos y ejecución rápida con Docker Compose

Para levantar todo el entorno de desarrollo local de forma reproducible sin instalar Rust ni PrusaSlicer en el host, solo se requiere **Docker Engine** y **Docker Compose v2**:

```bash
docker compose up --build
```

Docker Compose fusiona automáticamente `docker-compose.yml` con `docker-compose.override.yml` y levanta cuatro servicios coordinados:

| Servicio | Imagen / Dockerfile | Puerto local | Función |
|---|---|---|---|
| `frontend` | `Dockerfile.frontend` (Nginx 1.27.4 no-root) | **http://localhost:8080** | Sirve la SPA compilada en WebAssembly y reenvía `/api/` al backend (`frontend/nginx.dev.conf`) |
| `app` | `Dockerfile.backend` (Rust 1.98.1 + PrusaSlicer, UID `10001`) | Interno `8080` | API HTTP (`tiny_http`), laminador y workers en segundo plano |
| `postgres` | `postgres:16-alpine` (`max_connections=300`) | `localhost:5434` (`5432` interno) | Base de datos PostgreSQL 16 con volumen `lma-pg-data` y *healthcheck* (`pg_isready`) |
| `mailhog` | `mailhog/mailhog:v1.0.1` | **http://localhost:8025** (UI) / `1025` (SMTP) | Captura los correos emitidos por `lab.ma@fi.uba.ar` sin enviarlos a destinatarios reales |

- **Credenciales iniciales del superadministrador en desarrollo:** usuario `LMAFIUBA` (o `lab.ma@fi.uba.ar`). Definí `ADMIN_PASSWORD` en `.env` (mínimo 12 caracteres) antes de levantar; nunca commits el valor en el repositorio.
- **Detener el entorno conservando datos:** `docker compose down`
- **Detener y limpiar volúmenes locales (`lma-pg-data` y `lma-dev-data`):** `docker compose down -v`

Para instrucciones detalladas de despliegue en producción con **Docker Swarm** y **Traefik**, consultar **[`DEPLOY.md`](./DEPLOY.md)**.

---

## 2. Desarrollo nativo con Cargo y Trunk

Si se desea compilar y ejecutar el backend y el frontend nativamente fuera de contenedores:

### Prerrequisitos en el host (Ubuntu 24.04 / Debian / macOS)
- **Rust (`rustc` / `cargo` 1.98+)** con el target `wasm32-unknown-unknown` (`rustup target add wasm32-unknown-unknown`).
- **Trunk (`0.21.14`)** y **`wasm-bindgen-cli` (`0.2.129`)**:
  ```bash
  cargo install trunk --version 0.21.14 --locked
  cargo install wasm-bindgen-cli --version 0.2.129 --locked
  ```
- **PrusaSlicer** disponible en `PATH` (`sudo apt install prusa-slicer` o indicando la ruta en `SLICER_PROGRAM`).
- **Docker Compose** para levantar únicamente PostgreSQL 16 y MailHog.

### Paso 1: Levantar PostgreSQL 16 y MailHog
```bash
docker compose up -d postgres mailhog
```
PostgreSQL queda escuchando en `localhost:5434` (usuario `lma`, contraseña `lma_dev_password`, base `lma`).

### Paso 2: Ejecutar el backend (Terminal 1)
```bash
export DATABASE_URL=postgres://lma:lma_dev_password@localhost:5434/lma
export ADMIN_PASSWORD="<definilo-en-.env>"
export SMTP_HOST=127.0.0.1 SMTP_PORT=1025 SMTP_TLS=none
cargo run
```
El backend valida `DATABASE_URL`, aplica automáticamente las 16 migraciones de `migrations/`, garantiza el superadmin inicial y escucha en `http://0.0.0.0:8080`.

### Paso 3: Ejecutar el frontend con Trunk (Terminal 2)
```bash
cd frontend
trunk serve --open
```
Se abre en **http://localhost:3000** y reenvía `/api/` a `http://localhost:8080/api/` según `frontend/Trunk.toml`.

---

## 3. Tests automatizados (339 tests contra PostgreSQL)

El proyecto cuenta con una suite de **339 tests en el backend** (339 activos + 5 tests de integración de `prusa-slicer` marcados como `#[ignore]` para no exigir el binario instalado en entornos de CI ligeros), además de los tests unitarios del frontend.

Cada test de base de datos crea un esquema aislado (`CREATE SCHEMA lma_test_<pid>_<n>`) sobre la base indicada en `TEST_DATABASE_URL` y ejecuta las migraciones reales de PostgreSQL.

```bash
# 1. Asegurar que el contenedor de PostgreSQL 16 esté corriendo y saludable
docker compose up -d postgres

# 2. Ejecutar la suite completa del backend contra PostgreSQL (puerto 5434)
TEST_DATABASE_URL=postgres://lma:lma_dev_password@localhost:5434/lma \
DATABASE_URL=postgres://lma:lma_dev_password@localhost:5434/lma \
cargo test --all-targets -- --test-threads=1

# 3. (Opcional) Ejecutar los 5 tests de integración que invocan PrusaSlicer real
cargo test -- --ignored --test-threads=1

# 4. Ejecutar los tests unitarios del frontend (parser JSON, URLs y formularios)
cd frontend && cargo test
```

---

## 4. API HTTP (`/api/v1`)

Todas las rutas de la API comienzan con `/api/v1`. El backend extrae la IP real del cliente desde `X-Forwarded-For` y el esquema desde `X-Forwarded-Proto` cuando opera detrás de Traefik o Nginx.

| Método | Ruta | Acceso | Descripción |
|---|---|---|---|
| `GET` | `/api/v1/health` | Público | Verifica estado del servidor y ejecuta `SELECT 1` en PostgreSQL (`200 OK` o `503 Service Unavailable`) |
| `POST` | `/api/v1/print-requests` | Público | Crea una solicitud en estado `pendiente` |
| `GET` | `/api/v1/print-requests` | Personal | Lista todas las solicitudes con sus archivos y piezas |
| `POST` | `/api/v1/print-requests/status` | Público | Consulta progreso público de una solicitud mediante `ticket` y `email` |
| `POST` | `/api/v1/print-requests/{id}/submitted` | Público | Confirma fin de carga de archivos y encola correo `recibida` |
| `POST` | `/api/v1/print-requests/{id}/approve` | Personal | Aprueba técnicamente la solicitud, planifica piezas en agenda y encola correo `aprobada` |
| `POST` | `/api/v1/print-requests/{id}/reject` | Personal | Rechaza una solicitud pendiente indicando `reason` y encola correo `rechazada` |
| `POST` | `/api/v1/print-requests/{id}/cancel` | Personal | Cancela una solicitud aprobada o en ejecución indicando `reason` y encola correo `cancelada` |
| `PATCH` | `/api/v1/print-requests/{id}/parameters` | Personal | Ajusta parámetros técnicos y re-encola archivos en el worker de laminado |
| `POST` | `/api/v1/print-requests/{id}/files/{n}/gcode` | Personal | Sube G-code manual del operador (`multipart/form-data`, máx. `MAX_UPLOAD_BYTES`) |
| `POST` | `/api/v1/transfers/upload` | Público | Inicia transferencia por segmentos de un archivo `.stl` u `.obj` y preasigna espacio en disco |
| `POST` | `/api/v1/transfers/upload/chunk` | Público | Envía un segmento binario de hasta 64 KB; al completar el último valida la malla 3D y encola en el slicer |
| `POST` | `/api/v1/transfers/download` | Personal | Inicia descarga por segmentos de un modelo (`kind=stl`) o G-code (`kind=gcode`) |
| `GET` | `/api/v1/transfers/download/next` | Personal | Descarga el siguiente segmento binario de 64 KB |
| `GET` | `/api/v1/agenda` | Personal | Obtiene los turnos programados entre `from` y `to` |
| `PATCH` | `/api/v1/agenda/{id}` | Personal | Reprograma un turno en otra impresora o franja horaria |
| `POST` | `/api/v1/agenda/{id}/{acción}` | Personal | Acciones sobre un turno: `confirm`, `start`, `finish`, `fail`, `cancel` |
| `GET` | `/api/v1/stats` | Personal | Reporte de indicadores y estadísticas operativas por período |
| `GET` | `/api/v1/notifications` | Personal | Historial de correos en la cola Outbox (`sent_at` pendiente o enviado) |
| `GET` / `PATCH` | `/api/v1/email-settings` | Superadmin | Consulta o alterna el modo de remitente (`global` vs `operator`) |
| `POST` | `/api/v1/auth/login` | Público | Autentica con Argon2id, aplica rate-limit (5 intentos / 15 min → `429`) y emite cookie `lma_session` |
| `POST` | `/api/v1/auth/logout` | Personal | Invalida la sesión en PostgreSQL y limpia la cookie |
| `GET` | `/api/v1/auth/me` | Personal | Devuelve los datos del usuario autenticado |
| `PATCH` | `/api/v1/auth/password` | Personal | Cambia la contraseña propia (mín. 12 caracteres) y revoca otras sesiones |
| `GET` / `POST` / `PATCH` | `/api/v1/operators[/{id}[/active]]` | Superadmin | Alta, listado, edición y activación/desactivación de operadores |
| `GET` / `POST` / `PATCH` / `DELETE` | `/api/v1/printers[/{id}[/status]]` | Personal / Superadmin | Gestión de impresoras y cambio de estado (`available`, `maintenance`, `offline`) |

---

## 5. Configuración y variables de entorno (`*_FILE`)

Toda la configuración se inyecta por variables de entorno (o `.env` en desarrollo local; ver plantilla comentada en [`.env.example`](./.env.example)).

El módulo `src/config.rs` soporta de forma nativa el sufijo **`_FILE`** para cualquier variable (por ejemplo, `ADMIN_PASSWORD_FILE=/run/secrets/lma_admin_password`, `SMTP_PASSWORD_FILE=/run/secrets/lma_smtp_password`, `DATABASE_URL_FILE`). Si ` <NOMBRE>_FILE` está definida y apunta a un archivo legible, su contenido tiene prioridad sobre la variable `<NOMBRE>`, permitiendo inyectar secretos mediante **Docker Swarm Secrets** sin exponerlos en variables de entorno en texto plano.

| Variable | Valor por defecto | Descripción |
|---|---|---|
| `DATABASE_URL` | — (**Obligatoria**) | Cadena de conexión a PostgreSQL (`postgres://...` o `postgresql://...`). Validada estrictamente al arranque |
| `HOST` / `PORT` | `0.0.0.0` / `8080` | Dirección IP y puerto de escucha del servidor HTTP `tiny_http` |
| `PUBLIC_URL` | `http://localhost:8080` | URL pública base usada en enlaces dentro de correos electrónicos |
| `COOKIE_SECURE` | `true` si `PUBLIC_URL` es `https://` | Fuerza o desactiva el atributo `Secure` en la cookie de sesión `lma_session` |
| `CORS_ALLOWED_ORIGIN` | Vacío (mismo origen) | Origen permitido para cabeceras CORS; vacío cuando Traefik/Nginx unifica el origen |
| `FILES_DIR` | `data/files` (`/app/data/files` en Docker) | Ruta del volumen persistente donde `FileStore` guarda modelos 3D y archivos G-code |
| `STATIC_DIR` | `frontend/dist` (`/app/static` en Docker) | Directorio de activos estáticos del frontend cuando los sirve el backend |
| `MAX_UPLOAD_BYTES` | `52428800` (50 MiB) | Tamaño máximo en bytes permitido por archivo subido (`.stl`, `.obj`, `.gcode`) y tope del cuerpo HTTP |
| `SLICER_PROGRAM` | `prusa-slicer` | Binario ejecutado por el worker de laminado |
| `SLICER_PROFILE` | `slicer/config.ini` | Perfil base de PrusaSlicer; los presets rápidos se resuelven en `presets/*.ini` |
| `ADMIN_USERNAME` | `LMAFIUBA` | Nombre de usuario del superadministrador inicial |
| `ADMIN_EMAIL` | `lab.ma@fi.uba.ar` | Correo institucional del superadministrador inicial |
| `ADMIN_PASSWORD` / `ADMIN_PASSWORD_FILE` | — (**Obligatoria** en base vacía) | Contraseña inicial del superadmin (mínimo 12 caracteres, validada contra lista de claves comunes y hasheada con Argon2id) |
| `SESSION_HOURS` | `8` | Duración de las sesiones de operadores y superadmin en horas |
| `SMTP_HOST` | Deshabilitado (`mailhog` en dev) | Servidor SMTP (`mailhog` en Docker dev, `mock` para servidor local de prueba en consola, o SMTP de FIUBA en prod) |
| `SMTP_PORT` | `587` (`1025` en dev) | Puerto del servidor SMTP |
| `SMTP_TLS` | `starttls` (`none` en dev) | Modo TLS: `starttls`, `tls` (SMTPS implícito) o `none` |
| `SMTP_USER` / `SMTP_PASSWORD_FILE` | Vacío | Credenciales de autenticación SMTP |
| `SMTP_FROM` | `lab.ma@fi.uba.ar` | Dirección institucional remitente de todas las notificaciones del laboratorio |
| `TZ` | `America/Argentina/Buenos_Aires` | Zona horaria utilizada por el planificador de la agenda del laboratorio |

---

## 6. Estructura del proyecto

```
.
├── README.md                       Presentación general, inicio rápido, API y estimación de recursos
├── DEPLOY.md                       Guía de instalación reproducible (desarrollo local y Docker Swarm + Traefik)
├── ARQUITECTURA.md                 Documentación técnica de arquitectura, flujo extremo a extremo y decisiones
├── .env.example                    Plantilla segura de variables de entorno
├── .dockerignore                   Exclusión de secretos, artefactos y datos locales del contexto Docker
├── Cargo.toml / Cargo.lock         Manifiesto y versiones exactas del backend Rust
├── Dockerfile                      Imagen de producción del backend (idéntica a Dockerfile.backend)
├── Dockerfile.backend              Build multi-etapa del backend (Rust 1.98.1 + Debian bookworm-slim + PrusaSlicer, UID 10001)
├── Dockerfile.frontend             Build multi-etapa del frontend (Trunk WASM + Nginx 1.27.4-alpine no-root)
├── docker-compose.yml              Stack de referencia para Docker Swarm + Traefik (servicios frontend y app)
├── docker-compose.override.yml     Override de desarrollo local (builds locales, PostgreSQL 16 y MailHog)
├── migrations/                     16 migraciones versionadas de PostgreSQL (0001 a 0016)
├── slicer/                         Perfil base (config.ini) y presets rápidos (presets/rapido, solido, resistente, vase)
├── scripts/                        Scripts de prueba de carga concurrente, cliente lento y subida por segmentos
├── src/                            Código fuente del backend
│   ├── main.rs                     Arranque, subcomando healthcheck, workers y manejo de SIGTERM/SIGINT
│   ├── config.rs                   Carga de variables de entorno, soporte *_FILE y validación estricta de DATABASE_URL
│   ├── constants/                  Horarios del LMA, límites de archivos (20 archivos, 20 copias) y márgenes
│   ├── api/                        Enrutador HTTP, controladores, serialización JSON y cookies de sesión
│   ├── db/                         Acceso a PostgreSQL (PgPool, bloqueo asesor, FileStore en disco, Outbox)
│   ├── models/                     Entidades de dominio, validaciones, estados tipados y planificador (scheduler)
│   ├── protocol/                   Registro de sesiones de transferencia binaria por segmentos de 64 KB
│   ├── server/                     Adaptador tiny_http (4 workers), cabeceras X-Forwarded-*, multipart y estáticos
│   ├── service/                    Lógica de negocio, autenticación Argon2id, worker de laminado y worker SMTP
│   ├── slicer/                     Validación geométrica de mallas STL/OBJ y ejecución de PrusaSlicer
│   └── utils/                      Manejo de errores tipados, escapado JSON, logger UTC y limitador de intentos (rate limit)
└── frontend/                       Aplicación SPA en Rust + Leptos compilada a WebAssembly
    ├── Cargo.toml / Trunk.toml     Dependencias WASM (leptos 0.8, reqwest 0.12, web-sys 0.3) y proxy de desarrollo
    ├── nginx.conf / nginx.dev.conf Configuración de Nginx para Swarm y para desarrollo local con proxy /api/
    ├── index.html / *.css          Plantilla HTML y hojas de estilo locales (sin CDNs externos)
    └── src/                        Componentes UI, páginas, cliente HTTP reqwest y calendario interactivo
```

---

## 7. Estimación de recursos (Almacenamiento y Correos)

Con base en el relevamiento operativo del **Laboratorio de Manufactura Aditiva (LMA — FIUBA)**, el flujo habitual de trabajo es de **10 a 20 solicitudes por mes** (~120 a 240 solicitudes anuales, con picos académicos de hasta 30–60 solicitudes/mes) sobre el parque de impresoras FDM del laboratorio, más una dotación de **3 a 6 operadores/administradores activos** y entre **80 y 200 estudiantes/investigadores solicitantes** a lo largo del año.

### 7.1 Almacenamiento de archivos y dimensionamiento del volumen (`lma-files`)

El código valida y persiste en disco (`FILES_DIR`, montado en `/app/data/files`) únicamente los formatos detallados a continuación (`src/models/print_file.rs`, `src/slicer/stl_validation.rs` y `src/api/print_requests.rs`):

| Tipo de archivo | Formatos soportados en código | Tamaño promedio estimado | Tamaño máximo permitido (`MAX_UPLOAD_BYTES`) | Cantidad estimada (anual, 1–3 archivos/pedido) | Política de persistencia y retención |
|---|---|---|---|---|---|
| **Modelos 3D de entrada** | `.stl` (binario y ASCII), `.obj` | ~2–10 MB | **50 MiB** (`52.428.800 bytes`), máx. 20 archivos por solicitud | 120 a 720 archivos / año | Persistente en `/app/data/files/{request_id}/{file_number}.{stl\|obj}` durante la vida activa del pedido y garantía académica (1–2 años); depurable tras rechazo o archivado anual |
| **G-code laminado automático** | `.gcode` (generado por `prusa-slicer`) | ~3–15 MB | Determinado por la geometría del modelo validado | 120 a 720 archivos / año | Persistente en `/app/data/files/{request_id}/{file_number}.gcode` mientras el pedido está activo; **regenerable** a partir del STL/OBJ y los parámetros guardados en PostgreSQL |
| **G-code subido por operador** | `.gcode`, `.gco` (texto UTF-8 validado) | ~3–15 MB | **50 MiB** (`MAX_UPLOAD_BYTES`) | ~15 a 50 archivos / año (casos con ajustes manuales) | Persistente en `/app/data/files/{request_id}/{file_number}.gcode` (`gcode_origin = 'operador'`); no regenerable automáticamente, se conserva junto al historial del pedido |
| **Reportes y estadísticas** | JSON al vuelo (`GET /api/v1/stats`) | < 50 KB | No aplica | Bajo demanda | Efímero: se calcula dinámicamente desde PostgreSQL sin escribir archivos en disco |

*(Nota técnica: si en el futuro el laboratorio incorpora archivos comprimidos `.3mf`, basta agregar la variante en `ModelFormat` dentro de `src/models/print_file.rs`, ya que `PrusaSlicer` y `FileStore` operan por ruta en disco).*

**Proyección de espacio en disco para el volumen Docker `lma-files`:**
- **Escenario habitual** (200 pedidos/año × 2 archivos × ~12 MB entre modelo y G-code): **~4,8 GB / año**.
- **Escenario pico** (600 pedidos/año × 2,5 archivos × ~15 MB): **~22,5 GB / año**.
- **Dimensionamiento recomendado para SSTIC:** asignar un volumen persistente de **15 a 25 GB** para `lma-files` (y **2 a 5 GB** para la base PostgreSQL, cuyas filas ocupan < 50 MB/año), lo cual cubre entre **1 y 3 años de operación continua** con margen holgado para backups diarios.

### 7.2 Volumen de correos electrónicos (`lab.ma@fi.uba.ar`) y cola Outbox

Todas las notificaciones salen desde la cuenta institucional **`lab.ma@fi.uba.ar`** (con `Reply-To` opcional al correo del operador cuando el superadmin activa el modo `operator`). Cada solicitud genera como máximo **4 correos** a lo largo de su ciclo de vida, deduplicados en PostgreSQL mediante la restricción `UNIQUE (print_request_id, kind)`:
1. **`recibida`**: confirmación automática al solicitante con el código de ticket (`LMA-AAAA-MM-NNNNNN`) al terminar de subir los archivos.
2. **`aprobada`** o **`rechazada`**: aviso de validación técnica con fecha estimada o motivo de rechazo.
3. **`inicio`**: notificación cuando comienza a imprimirse la primera pieza en el laboratorio.
4. **`listo`** o **`cancelada`**: aviso de trabajo finalizado listo para retirar en el LMA, o notificación de cancelación con su motivo.

| Métrica | Operación habitual (10–20 pedidos/mes) | Pico académico (30–60 pedidos/mes) |
|---|---|---|
| **Correos por mes** | **40 a 80 correos / mes** | **120 a 240 correos / mes** |
| **Correos por año** | **480 a 960 correos / año** | **1.440 a 2.880 correos / año** |
| **Promedio diario (días hábiles)** | **~2 a 4 correos / día** | **~6 a 12 correos / día** (ráfagas puntuales de 20–30 al aprobar tandas) |

**Justificación del desacoplamiento con patrón Outbox en PostgreSQL:**
El envío SMTP nunca se realiza dentro del hilo que atiende la petición HTTP, evitando que una demora o caída temporal del servidor SMTP institucional bloquee al operador o falle la transacción del usuario. En su lugar, la notificación se inserta en la tabla `notifications` (`sent_at = NULL`) dentro de la misma transacción PostgreSQL que cambia el estado del pedido, y un hilo worker dedicado (`src/service/email_service.rs`) despierta por canal `mpsc` (o cada 60 segundos en reintento automático), envía los mensajes pendientes con timeout de 15 s y registra `sent_at`. Para un volumen de 2 a 12 correos diarios, este patrón Outbox en PostgreSQL ofrece entrega garantizada (*at-least-once*) sin el costo operativo ni de memoria de mantener un broker externo (RabbitMQ/Redis).

---

## 8. Problemas frecuentes

- **`DATABASE_URL no está definida` o `debe usar el esquema postgres://`:** el backend exige `DATABASE_URL` con esquema `postgres://` o `postgresql://`. Con `docker compose up` ya está preconfigurada en `docker-compose.override.yml`; con `cargo run`, exportar `DATABASE_URL=postgres://lma:lma_dev_password@localhost:5434/lma`.
- **Puerto `5434` o `8080` en uso al levantar Docker Compose:** cambiar `POSTGRES_PORT` o `APP_PORT` en el entorno (por ejemplo `APP_PORT=8081 POSTGRES_PORT=5435 docker compose up`).
- **`password authentication failed for user "lma"`:** el volumen `lma-pg-data` fue inicializado previamente con otra contraseña. En desarrollo local, recrearlo con `docker compose down -v && docker compose up --build`.
- **Error `429 Too Many Requests` al iniciar sesión:** el limitador de fuerza bruta bloquea la cuenta durante 15 minutos tras 5 intentos fallidos consecutivos.

---

## Limitaciones conocidas (mitigar antes de producción)

| ID | Limitación | Mitigación recomendada |
|----|-----------|------------------------|
| **R1** | **Slowloris / conexiones lentas:** el servidor HTTP (`tiny_http`, `src/server/server.rs`) no fija un timeout de lectura de socket. Un cliente que abre las 4 conexiones de worker y envía el cuerpo lentamente puede dejar inaccesible la API. | Configurar `respondingTimeouts.readTimeout` en **Traefik** (proxy reverso de producción) o migrar el servidor HTTP a uno con timeouts nativos. |
| **R2** | **Sin cuota global ni retención de archivos:** los endpoints anónimos (`POST /api/v1/print-requests`, subida de STL/G-code, `/submitted`) no tienen rate limit ni cuota de disco; cada solicitud permite hasta 20 archivos de 50 MiB. No hay borrado automático de archivos de solicitudes rechazadas o canceladas. | Agregar rate limit por IP (requiere corregir la lectura de `X-Forwarded-For` en `src/server/server.rs`), cuota global de disco y una política de retención/borrado de archivos huérfanos. |


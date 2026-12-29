# Despliegue — LMA (Solicitudes de impresión 3D)

Guía operativa paso a paso para reproducir el sistema sin intervención de los desarrolladores.
Cubre tres escenarios: desarrollo local con Docker Compose, despliegue en Docker Swarm (test/producción en FIUBA) y arquitectura de dos contenedores (frontend y backend separados).

> Esta documentación describe el **estado real del repositorio** (`Dockerfile`, `Dockerfile.backend`, `Dockerfile.frontend`, `docker-compose.yml`, `docker-compose.override.yml`, `src/`). No modifique estos archivos directamente salvo que sea parte del flujo de despliegue indicado.

---

## 1. Entorno de desarrollo local con Docker Compose

Este escenario levanta el backend, el frontend, PostgreSQL 16 y MailHog con un solo comando. Está pensado para desarrollo local y pruebas de integración.

### Prerrequisitos
- **Docker Engine** instalado
- **Docker Compose v2** (`docker compose`) instalado

### Levantar el entorno

Desde la raíz del proyecto:

```bash
docker compose -f docker-compose.yml -f docker-compose.override.yml up --build
```

Esto levanta:

| Servicio | Puerto local | Función |
|---|---|---|
| `frontend` | `http://localhost:8080` | SPA en WebAssembly servida por Nginx (no-root) |
| `app` | Interno `8080` (no expuesto al host) | API Rust + PrusaSlicer, usuario no-root `lma` (UID 10001) |
| `postgres` | `localhost:5434` (mapeado a `5432` interno) | PostgreSQL 16 con volumen `lma-pg-data` y `max_connections=300` |
| `mailhog` | `http://localhost:8025` (UI) / `1025` (SMTP) | Captura correos enviados por `lab.ma@fi.uba.ar` |

### Variables de entorno (desarrollo)
Configuradas por defecto en `docker-compose.override.yml`:
- `DATABASE_URL=postgres://lma:lma_dev_password@postgres:5432/lma`
- `ADMIN_PASSWORD` (definir en `.env`, mínimo 12 caracteres; sin valor por defecto)
- `COOKIE_SECURE=false` (sin HTTPS en desarrollo local)
- `SMTP_HOST=mailhog`, `SMTP_PORT=1025`, `SMTP_TLS=none`

### Ejecutar la suite de pruebas (339 tests)
Con PostgreSQL ya levantado, desde la raíz del proyecto:

```bash
TEST_DATABASE_URL=postgres://lma:lma_dev_password@localhost:5434/lma \
DATABASE_URL=postgres://lma:lma_dev_password@localhost:5434/lma \
cargo test --all-targets -- --test-threads=1
```

Resultado esperado: **330 passed, 0 failed, 5 ignored** (los 5 ignorados requieren `prusa-slicer` instalado en el host).

### Apagar
```bash
docker compose -f docker-compose.yml -f docker-compose.override.yml down
```

Para borrar también los datos (volúmenes `lma-pg-data` y `lma-dev-data`):
```bash
docker compose -f docker-compose.yml -f docker-compose.override.yml down -v
```

---

## 2. Despliegue en test/producción (Docker Swarm + Traefik)

Este escenario está definido en `docker-compose.yml` y está preparado para desplegarse en la infraestructura institucional (SSTIC) mediante Docker Swarm detrás del proxy reverso **Traefik**.

### 2.1. Creación de Docker Secrets (única vez)

El backend lee los secretos mediante Docker Swarm Secrets (`*_FILE`). Cúelos antes del primer despliegue:

```bash
# Contraseña del superadministrador inicial (mínimo 12 caracteres)
echo -n '<CONTRASEÑA_ADMIN>' | docker secret create lma_admin_password -

# Contraseña del usuario SMTP institucional
echo -n '<CONTRASEÑA_SMTP>' | docker secret create lma_smtp_password -

# Verificar
docker secret ls
```

### 2.2. Variables de entorno requeridas
Antes del despliegue, exporte en su entorno (o tenga definidas en su shell):

| Variable | Descripción | Ejemplo |
|---|---|---|
| `LMA_IMAGE` | Imagen del backend publicada en el registro institucional | `registry.fi.uba.ar/lma/proyecto-lma:0.1.0` |
| `LMA_DOMAIN` | Dominio público del sitio (Traefik enrutará aquí) | `lma.fi.uba.ar` |
| `PUBLIC_URL` | URL pública completa para enlaces de correos | `https://lma.fi.uba.ar` |
| `DATABASE_URL` | Cadena de conexión a PostgreSQL 14+ de SSTIC | `postgres://usuario:pass@db-sstic:5432/lma` |
| `SMTP_HOST` | Servidor SMTP institucional | `smtp.fi.uba.ar` |
| `SMTP_PORT` | Puerto SMTP (587/465/25) | `587` |
| `SMTP_USER` | Usuario SMTP (opcional) | `lab.ma@fi.uba.ar` |
| `SMTP_FROM` | Remitente institucional | `lab.ma@fi.uba.ar` |
| `SMTP_TLS` | Modo TLS: `starttls`, `tls` o `none` | `starttls` |

> `ADMIN_PASSWORD_FILE` y `SMTP_PASSWORD_FILE` están ya preconfigurados en `docker-compose.yml` apuntando a `/run/secrets/lma_admin_password` y `/run/secrets/lma_smtp_password`, por lo que no es necesario definirlos en el entorno.

### 2.3. Despliegue del stack

```bash
docker stack deploy -c docker-compose.yml lma
```

Verificar estado del servicio:
```bash
docker service ls
docker service ps lma_app
```

### 2.4. Verificación de salud
El backend expone el endpoint de salud (que también usa el `HEALTHCHECK` del contenedor):

```bash
curl https://lma.fi.uba.ar/api/v1/health
```

Respuesta esperada: `HTTP/1.1 200 OK` con cuerpo que incluya `Database: OK`.

### 2.5. Actualización segura (una sola réplica)
El stack está configurado con `replicas: 1`, `order: stop-first` y `failure_action: rollback` para evitar que dos réplicas coexistan y evitar la superposición de turnos en la agenda. Para actualizar:

```bash
docker stack deploy -c docker-compose.yml lma
```

Swarm detiene la réplica anterior antes de iniciar la nueva, respetando el `HEALTHCHECK` de 30 segundos de intervalo y 15 segundos de periodo inicial.

---

## 3. Despliegue desacoplado (Frontend y Backend en contenedores separados)

El repositorio incluye dos Dockerfiles independientes para que SSTIC pueda escalar o aislar los componentes si lo requiere:

| Imagen | Dockerfile | Puerto interno | Contenido |
|---|---|---|---|
| `proyecto-lma-backend` | `Dockerfile.backend` | `8080` | API Rust + PrusaSlicer, usuario `lma` (UID 10001) |
| `proyecto-lma-frontend` | `Dockerfile.frontend` | `8080` | SPA WASM compilada con Trunk, servida por Nginx (no-root) |

### Configuración con Traefik
Behind Traefik, enrute las rutas de la siguiente manera:

- `https://lma.fi.uba.ar/` → servicio `frontend` (puerto 8080)
- `https://lma.fi.uba.ar/api/` → servicio `backend` (puerto 8080)

Esto permite escalar el frontend y el backend de forma independiente, útil si el volumen de solicitudes de impresión crece y se requiere más capacidad en el laminado (backend) o en la presentación (frontend).

---

## 4. Verificación de integridad tras despliegue

1. **Health check:**
   ```bash
   curl https://lma.fi.uba.ar/api/v1/health
   ```
   Debe responder `200 OK` con `Database: OK`.

2. **Crear una solicitud de prueba:**
   ```bash
   curl -X POST https://lma.fi.uba.ar/api/v1/print-requests \
     -d "name=Test" -d "email=test@fi.uba.ar" -d "description=Pieza de prueba"
   ```

3. **Verificar correo en MailHog (desarrollo) o buzón institucional (producción):**
   En desarrollo, abrir `http://localhost:8025` y buscar el correo de `lab.ma@fi.uba.ar` con asunto de confirmación (`recibida`).

---

## 5. Operación y respaldos

- **Logs:** el backend y el frontend emiten a `stdout`/`stderr`. Usar `docker compose logs -f app` o `docker service logs lma_app`.
- **Respaldo de base de datos:** `pg_dump -Fc "$DATABASE_URL" > lma_backup.dump`
- **Respaldo de archivos:** respaldar el volumen `lma-files` (`/app/data/files`) donde residen los modelos 3D y G-code.
- **Restauración:** levantar una base vacía y ejecutar `pg_restore -d "$DATABASE_URL" lma_backup.dump`, manteniendo `/app/data/files` sincronizado.

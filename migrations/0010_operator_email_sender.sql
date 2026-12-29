-- Configuración de remitente para las notificaciones:
--   'global'   → todos los correos salen con el remitente global del servidor (SMTP_FROM)
--   'operator' → 'recibida' usa el global; 'inicio' y 'listo' usan el email del operador que aprobó
CREATE TABLE email_settings (
    id          BIGINT PRIMARY KEY CHECK (id = 1),
    sender_mode TEXT    NOT NULL DEFAULT 'global'
                CHECK (sender_mode IN ('global', 'operator'))
);

INSERT INTO email_settings (id, sender_mode) VALUES (1, 'global');

-- Quién aprobó la solicitud, para poder usar su email como remitente si corresponde.
ALTER TABLE print_requests ADD COLUMN approved_by_user_id BIGINT REFERENCES users(id);

-- Remitente específico de cada notificación (NULL = usar SMTP_FROM global).
ALTER TABLE notifications ADD COLUMN sender_email TEXT;

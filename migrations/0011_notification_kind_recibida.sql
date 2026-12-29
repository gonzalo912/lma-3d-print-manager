-- Amplía los tipos de notificación permitidos sin reconstruir la tabla.
ALTER TABLE notifications DROP CONSTRAINT notifications_kind_check;
ALTER TABLE notifications
    ADD CONSTRAINT notifications_kind_check
    CHECK (kind IN ('recibida', 'inicio', 'listo'));

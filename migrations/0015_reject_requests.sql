-- Permite registrar el rechazo de una solicitud y su motivo.
ALTER TABLE print_requests DROP CONSTRAINT print_requests_status_check;
ALTER TABLE print_requests
    ADD CONSTRAINT print_requests_status_check
    CHECK (status IN ('pendiente', 'aprobada', 'en_ejecucion', 'finalizada', 'rechazada'));

ALTER TABLE print_requests ADD COLUMN rejection_reason TEXT;

ALTER TABLE notifications DROP CONSTRAINT notifications_kind_check;
ALTER TABLE notifications
    ADD CONSTRAINT notifications_kind_check
    CHECK (kind IN ('recibida', 'aprobada', 'rechazada', 'inicio', 'listo'));

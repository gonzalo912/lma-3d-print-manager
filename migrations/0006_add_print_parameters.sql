-- Parámetros de impresión que el solicitante puede indicar al crear la solicitud.
-- Todos son opcionales: la persona completa los que conoce y deja en blanco los que no.
-- Si queda algún campo vacío, marca params_unknown = TRUE para poder enviar igual; el
-- operador los completa más tarde con el perfil de la impresora.
ALTER TABLE print_requests ADD COLUMN material       TEXT;
ALTER TABLE print_requests ADD COLUMN layer_height   DOUBLE PRECISION;
ALTER TABLE print_requests ADD COLUMN infill_percent BIGINT;
ALTER TABLE print_requests ADD COLUMN infill_pattern TEXT;
ALTER TABLE print_requests ADD COLUMN supports       BOOLEAN ;
ALTER TABLE print_requests ADD COLUMN orientation    TEXT;
ALTER TABLE print_requests ADD COLUMN quality        TEXT;
ALTER TABLE print_requests
    ADD COLUMN params_unknown BOOLEAN NOT NULL DEFAULT FALSE ;

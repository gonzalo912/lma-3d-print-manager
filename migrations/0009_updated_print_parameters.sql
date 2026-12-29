-- Los parámetros que ajusta el laboratorio, cada uno al lado de su par del solicitante.
-- Los del solicitante (0006) no se tocan: quedan como los mandó. NULL es "sin ajuste".
-- Al imprimir, el ajuste reemplaza al del solicitante: COALESCE(material_updated, material).
ALTER TABLE print_requests ADD COLUMN material_updated       TEXT;
ALTER TABLE print_requests ADD COLUMN layer_height_updated   DOUBLE PRECISION;
ALTER TABLE print_requests ADD COLUMN infill_percent_updated BIGINT;
ALTER TABLE print_requests ADD COLUMN infill_pattern_updated TEXT;
ALTER TABLE print_requests ADD COLUMN supports_updated       BOOLEAN;
ALTER TABLE print_requests ADD COLUMN orientation_updated    TEXT;
ALTER TABLE print_requests ADD COLUMN quality_updated        TEXT;

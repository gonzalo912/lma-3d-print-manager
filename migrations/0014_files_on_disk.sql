-- Los modelos y los G-code pasan a guardarse en disco, en la carpeta FILES_DIR. La base
-- guarda la ruta de cada archivo relativa a esa carpeta y el tamaño del modelo.
-- Se usa DROP COLUMN en lugar de reconstruir la tabla porque `pieces` tiene una clave
-- foránea hacia `print_files`; por eso model_path y size_bytes llevan un DEFAULT.
ALTER TABLE print_files ADD COLUMN model_path TEXT NOT NULL DEFAULT '';
ALTER TABLE print_files ADD COLUMN gcode_path TEXT;
ALTER TABLE print_files ADD COLUMN size_bytes BIGINT NOT NULL DEFAULT 0;

UPDATE print_files
SET size_bytes = octet_length(stl),
    model_path = print_request_id::TEXT || '/' || file_number::TEXT ||
                 CASE WHEN lower(file_name) LIKE '%.obj' THEN '.obj' ELSE '.stl' END,
    gcode_path = CASE WHEN gcode IS NOT NULL THEN print_request_id::TEXT || '/' || file_number::TEXT || '.gcode' END;

ALTER TABLE print_files DROP COLUMN stl;
ALTER TABLE print_files DROP COLUMN gcode;

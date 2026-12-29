-- Estado del laminado de cada archivo:
--   'pending' → esperando a que el slicer lo procese
--   'done'    → el G-code ya está en la columna gcode
--   'error'   → falló; el motivo queda en slicing_error
ALTER TABLE print_files
    ADD COLUMN slicing_status TEXT NOT NULL DEFAULT 'pending'
    CHECK (slicing_status IN ('pending', 'done', 'error'));

ALTER TABLE print_files ADD COLUMN slicing_error TEXT;
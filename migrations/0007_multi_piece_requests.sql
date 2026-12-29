-- Una solicitud puede traer varios archivos, y cada archivo se imprime una o más veces.
--   print_requests → el ticket       (LMA-2026-11-00042)
--   print_files    → cada STL subido, guardado una sola vez
--   pieces         → cada cosa a imprimir: el subticket (LMA-2026-11-00042-03)
-- Si piden 2 copias de ala.stl, hay un archivo y dos piezas que apuntan a él.
-- La cantidad no se guarda: es la cantidad de piezas de ese archivo.

-- Estado de la solicitud. 'pendiente' hasta que un operador la aprueba; después
-- avanza sola según el estado de sus piezas.
ALTER TABLE print_requests
    ADD COLUMN status TEXT NOT NULL DEFAULT 'pendiente'
    CONSTRAINT print_requests_status_check CHECK (status IN ('pendiente', 'aprobada', 'en_ejecucion', 'finalizada'));

-- print_files pasa a identificarse por (solicitud, número de archivo). Se recrea la tabla
-- para reemplazar la clave primaria anterior y copiar los archivos existentes.
-- El índice one_file_per_print_request de la migración 0004 desaparece al borrar la tabla.
CREATE TABLE print_files_new (
    print_request_id  BIGINT NOT NULL REFERENCES print_requests(id),
    file_number       BIGINT NOT NULL CHECK (file_number >= 1),
    file_name         TEXT    NOT NULL,
    stl               BYTEA    NOT NULL,
    -- Un solo G-code por archivo: el que genera el slicer ('auto'), hasta que un
    -- operador sube el suyo ('operador') y lo reemplaza.
    gcode             BYTEA,
    gcode_origin      TEXT    NOT NULL DEFAULT 'auto'
                      CHECK (gcode_origin IN ('auto', 'operador')),
    -- Duración estimada del G-code vigente, para que la agenda sepa cuánto ocupa.
    estimated_minutes DOUBLE PRECISION,
    slicing_status    TEXT    NOT NULL DEFAULT 'pending'
                      CHECK (slicing_status IN ('pending', 'done', 'error')),
    slicing_error     TEXT,
    created_at        TEXT    NOT NULL DEFAULT (to_char(CURRENT_TIMESTAMP AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')),
    PRIMARY KEY (print_request_id, file_number)
);

-- Hasta ahora había un archivo por solicitud: pasa a ser el archivo 1.
INSERT INTO print_files_new
    (print_request_id, file_number, file_name, stl, gcode, slicing_status, slicing_error, created_at)
SELECT print_request_id, 1, file_name, stl, gcode, slicing_status, slicing_error, created_at
FROM print_files;

DROP TABLE print_files;
ALTER TABLE print_files_new RENAME TO print_files;

CREATE TABLE pieces (
    print_request_id BIGINT NOT NULL,
    piece_number     BIGINT NOT NULL CHECK (piece_number >= 1),
    file_number      BIGINT NOT NULL,
    status           TEXT    NOT NULL DEFAULT 'pendiente'
                     CHECK (status IN ('pendiente', 'programada', 'en_ejecucion', 'finalizada', 'cancelada')),
    PRIMARY KEY (print_request_id, piece_number),
    FOREIGN KEY (print_request_id, file_number) REFERENCES print_files (print_request_id, file_number)
);

-- Cada archivo que ya existía se imprime una vez: su pieza es la 1.
INSERT INTO pieces (print_request_id, piece_number, file_number)
SELECT print_request_id, 1, 1 FROM print_files;

-- Lo que la agenda no guardaba de cada intento de impresión y hacen falta para las
-- estadísticas. Se completa cuando el operador arranca y termina la pieza.
--   started_at / finished_at → cuándo empezó y terminó de verdad (el turno planeado sigue
--                              en start_at / end_at). Formato "AAAA-MM-DDTHH:MM", hora del
--                              laboratorio, igual que el resto de la agenda.
--   filament_mm              → mm de filamento que dice el G-code con el que se imprimió.
--                              Se copia del archivo al empezar, para que un cambio posterior
--                              del G-code no altere lo que gastó este intento.
--   notes                    → comentario libre del operador.
-- Los intentos que terminaron antes de esta migración quedan con estas columnas vacías.
ALTER TABLE agenda_entries ADD COLUMN started_at    TEXT;
ALTER TABLE agenda_entries ADD COLUMN finished_at   TEXT;
ALTER TABLE agenda_entries ADD COLUMN filament_mm   DOUBLE PRECISION CHECK (filament_mm IS NULL OR filament_mm > 0);
ALTER TABLE agenda_entries ADD COLUMN notes         TEXT;

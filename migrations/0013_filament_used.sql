-- Filamento que gasta cada archivo según su G-code vigente (el automático o el del
-- operador), en mm. Es el dato de "material usado" de las estadísticas. Vacío si el G-code
-- no lo trae. Se guarda el largo y no los gramos porque la densidad del perfil del slicer
-- (slicer/config.ini) es 0 y PrusaSlicer escribe 0 g.
ALTER TABLE print_files ADD COLUMN filament_mm DOUBLE PRECISION CHECK (filament_mm IS NULL OR filament_mm > 0);

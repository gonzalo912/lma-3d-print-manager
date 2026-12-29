/// Horario de atención del laboratorio por día, de lunes (0) a domingo (6), como
/// (hora de apertura, hora de cierre). `None` = cerrado. Una impresión tiene que
/// arrancar dentro de este horario (alguien la pone a imprimir a mano), pero puede
/// seguir imprimiendo después del cierre.
pub(crate) const LAB_HOURS: [Option<(u32, u32)>; 7] = [
    Some((13, 22)), // lunes
    Some((14, 20)), // martes
    Some((13, 22)), // miércoles
    Some((13, 20)), // jueves
    Some((14, 20)), // viernes
    None,           // sábado
    None,           // domingo
];

/// El planificador sugiere arrancar una impresión como muy tarde estos minutos antes del
/// cierre (con cierre a las 22, a las 21:45), para no demorar a los operadores. A mano se
/// puede arrancar hasta el cierre mismo.
pub(crate) const LAST_SUGGESTED_START_MINUTES: i64 = 15;

/// margen de tiempo agregado por el slicer (en minutos)
pub(crate) const SLICER_MARGIN_MINUTES: f64 = 30.0;

/// margen adicional de tiempo después de la impresión para enfriado y pos-procesado (en minutos)
pub(crate) const POST_PROCESSING_MARGIN_MINUTES: f64 = 30.0;

pub(crate) const TOTAL_MARGIN_MINUTES: f64 = SLICER_MARGIN_MINUTES + POST_PROCESSING_MARGIN_MINUTES;

/// días de margen que se suman a la fecha estimada de finalización que se le informa al solicitante
pub(crate) const READY_MARGIN_DAYS: i64 = 1;

pub(crate) const MAX_FILES_PER_REQUEST: i64 = 20;

pub(crate) const MAX_COPIES_PER_FILE: u32 = 20;

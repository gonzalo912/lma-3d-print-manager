//! Utilidades para hilos de larga vida: aislamiento de `panic!`, reinicio con backoff y
//! parada ordenada con `JoinHandle` guardados. Solo usa la biblioteca estándar.

use std::any::Any;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::logger::{log_error, log_info};

/// Espera antes de relanzar un hilo que paniqueó, para no entrar en un bucle caliente.
pub(crate) const RESTART_BACKOFF: Duration = Duration::from_millis(500);
/// Plazo total que `WorkerSet::join_all` espera a que terminen los hilos en curso.
const JOIN_TIMEOUT: Duration = Duration::from_secs(10);
const JOIN_POLL: Duration = Duration::from_millis(10);
/// Cada cuánto un worker de cola revisa la señal de parada mientras no llegan ítems.
const STOP_POLL: Duration = Duration::from_millis(100);

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "pánico sin mensaje".to_string()
    }
}

/// Ejecuta `f` aislando cualquier `panic!`. Si paniquea, devuelve su mensaje.
pub(crate) fn catch_panic<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    panic::catch_unwind(AssertUnwindSafe(f)).map_err(|payload| panic_message(payload.as_ref()))
}

/// Consume `receiver` ítem por ítem hasta que se cierre el canal o se pida parar.
/// Un `panic!` en `process` no detiene el bucle: se registra, se informa a `on_panic`
/// para que marque el ítem como fallido y el worker sigue con el siguiente.
pub(crate) fn process_each<T>(
    receiver: &Receiver<T>,
    stop: &AtomicBool,
    mut process: impl FnMut(&T),
    mut on_panic: impl FnMut(&T, &str),
) {
    while !stop.load(Ordering::SeqCst) {
        let item = match receiver.recv_timeout(STOP_POLL) {
            Ok(item) => item,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if let Err(message) = catch_panic(|| process(&item)) {
            log_error(&format!("Pánico al procesar un ítem: {message}"));
            on_panic(&item, &message);
        }
    }
}

/// Ejecuta `body` en un hilo propio. Si `body` paniquea, lo relanza tras `RESTART_BACKOFF`
/// mientras `stop` no esté activo. Cuando `body` retorna normalmente, el hilo termina.
pub(crate) fn supervise<F>(
    name: &str,
    stop: Arc<AtomicBool>,
    mut body: F,
) -> io::Result<JoinHandle<()>>
where
    F: FnMut() + Send + 'static,
{
    let thread_name = name.to_string();
    thread::Builder::new()
        .name(thread_name.clone())
        .spawn(move || {
            loop {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                match catch_panic(&mut body) {
                    Ok(()) => return,
                    Err(message) => {
                        log_error(&format!(
                            "El hilo {thread_name} sufrió un pánico: {message}. Se reinicia"
                        ));
                        thread::sleep(RESTART_BACKOFF);
                    }
                }
            }
        })
}

/// Hilos supervisados de un componente, con una señal de parada compartida.
pub(crate) struct WorkerSet {
    stop: Arc<AtomicBool>,
    handles: Vec<(String, JoinHandle<()>)>,
}

impl WorkerSet {
    pub(crate) fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            handles: Vec::new(),
        }
    }

    pub(crate) fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    pub(crate) fn spawn<F>(&mut self, name: &str, body: F) -> io::Result<()>
    where
        F: FnMut() + Send + 'static,
    {
        let handle = supervise(name, Arc::clone(&self.stop), body)?;
        self.handles.push((name.to_string(), handle));
        Ok(())
    }

    pub(crate) fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Espera a cada hilo hasta `JOIN_TIMEOUT`. Un hilo que no termina a tiempo se registra
    /// y se abandona; nunca bloquea el apagado de forma indefinida.
    pub(crate) fn join_all(self) {
        let deadline = Instant::now() + JOIN_TIMEOUT;
        for (name, handle) in self.handles {
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(JOIN_POLL);
            }
            if !handle.is_finished() {
                log_error(&format!("El hilo {name} no terminó a tiempo; se abandona"));
                continue;
            }
            if handle.join().is_err() {
                log_error(&format!(
                    "El hilo {name} terminó con pánico fuera de la supervisión"
                ));
            }
        }
        log_info("Hilos de trabajo detenidos");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    #[test]
    fn test_catch_panic_returns_the_panic_message() {
        assert_eq!(catch_panic(|| 7), Ok(7));
        assert_eq!(
            catch_panic(|| panic!("fallo esperado")),
            Err::<(), _>("fallo esperado".to_string())
        );
    }

    #[test]
    fn test_process_each_keeps_processing_after_a_panicking_item() {
        let (sender, receiver) = mpsc::channel::<i64>();
        for item in [1, 2, 3] {
            sender.send(item).unwrap();
        }
        drop(sender);

        let mut processed = Vec::new();
        let mut failed = Vec::new();
        process_each(
            &receiver,
            &AtomicBool::new(false),
            |item| {
                if *item == 2 {
                    panic!("ítem corrupto");
                }
                processed.push(*item);
            },
            |item, message| failed.push((*item, message.to_string())),
        );

        assert_eq!(processed, vec![1, 3]);
        assert_eq!(failed, vec![(2, "ítem corrupto".to_string())]);
    }

    #[test]
    fn test_supervise_restarts_a_worker_that_panicked() {
        let runs = Arc::new(AtomicUsize::new(0));
        let runs_in_worker = Arc::clone(&runs);
        let handle = supervise(
            "prueba-reinicio",
            Arc::new(AtomicBool::new(false)),
            move || {
                if runs_in_worker.fetch_add(1, Ordering::SeqCst) == 0 {
                    panic!("primer intento");
                }
            },
        )
        .unwrap();

        handle.join().unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn test_join_all_tolerates_a_worker_that_keeps_panicking() {
        let mut workers = WorkerSet::new();
        workers.spawn("roto", || panic!("siempre roto")).unwrap();
        workers.request_stop();
        workers.join_all();
    }
}

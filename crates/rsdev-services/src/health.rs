use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use uuid::Uuid;

use crate::log_stream::Event;

const CHECK_INTERVAL: Duration = Duration::from_secs(5);
/// Tant que l'app ne repond pas (demarrage), on reessaie plus souvent.
const RETRY_INTERVAL: Duration = Duration::from_secs(1);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
/// Le pas d'attente entre deux pings : un arret est vu sans attendre la fin de l'intervalle.
const TICK: Duration = Duration::from_millis(100);

/// Ping periodique de l'URL d'une app tant qu'elle tourne, sur son propre thread —
/// distingue "le process tourne" de "l'app repond vraiment".
///
/// Le thread s'arrete sur une demande d'arret (`stop_requested`) comme quand l'app s'est
/// terminee d'elle-meme (`finished`) : sans ce second signal, il pingerait pour toujours une
/// app sortie seule, et chaque relance en ajouterait un.
pub fn spawn_health_watcher(
    id: Uuid,
    url: String,
    stop_requested: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    tx: mpsc::Sender<Event>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let over = || stop_requested.load(Ordering::SeqCst) || finished.load(Ordering::SeqCst);
        // Laisse le process le temps de demarrer avant le premier ping.
        if !wait(Duration::from_secs(1), &over) {
            return;
        }
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(REQUEST_TIMEOUT))
            // Un 404 ou un 401 est une reponse : l'app tourne. Sans ceci, ureq en fait une erreur.
            .http_status_as_error(false)
            .build()
            .new_agent();
        while !over() {
            let healthy = ping(&agent, &url);
            // L'app a pu s'arreter pendant le ping : son etat ne doit plus bouger.
            if over() || tx.send(Event::HealthChanged(id, healthy)).is_err() {
                return;
            }
            let pause = if healthy {
                CHECK_INTERVAL
            } else {
                RETRY_INTERVAL
            };
            if !wait(pause, &over) {
                return;
            }
        }
    })
}

/// Attend `duration` par petits pas ; faux si `over` devient vrai entre-temps.
fn wait(duration: Duration, over: &impl Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + duration;
    while std::time::Instant::now() < deadline {
        if over() {
            return false;
        }
        std::thread::sleep(TICK.min(deadline.saturating_duration_since(std::time::Instant::now())));
    }
    !over()
}

fn ping(agent: &ureq::Agent, url: &str) -> bool {
    agent
        .get(url)
        .call()
        .map(|resp| resp.status().as_u16() < 500)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Un serveur qui repond `status` a chaque requete.
    fn server(status: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buffer = [0u8; 1024];
                let _ = stream.read(&mut buffer);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        });
        url
    }

    fn first_health(
        url: String,
    ) -> (
        bool,
        Arc<AtomicBool>,
        std::thread::JoinHandle<()>,
        mpsc::Receiver<Event>,
    ) {
        let (tx, rx) = mpsc::channel();
        let finished = Arc::new(AtomicBool::new(false));
        let handle = spawn_health_watcher(
            Uuid::new_v4(),
            url,
            Arc::new(AtomicBool::new(false)),
            finished.clone(),
            tx,
        );
        let Ok(Event::HealthChanged(_, healthy)) = rx.recv_timeout(Duration::from_secs(10)) else {
            panic!("no health event");
        };
        (healthy, finished, handle, rx)
    }

    #[test]
    fn a_client_error_still_means_the_app_answers() {
        let (healthy, finished, handle, _rx) = first_health(server("404 Not Found"));
        assert!(healthy);
        finished.store(true, Ordering::SeqCst);
        handle.join().unwrap();
        let (healthy, finished, handle, _rx) = first_health(server("503 Service Unavailable"));
        assert!(!healthy);
        finished.store(true, Ordering::SeqCst);
        handle.join().unwrap();
    }

    #[test]
    fn the_watcher_stops_when_the_app_ends_on_its_own() {
        let (_, finished, handle, rx) = first_health(server("200 OK"));
        finished.store(true, Ordering::SeqCst);
        let start = std::time::Instant::now();
        handle.join().unwrap();
        // Bien avant la fin de l'intervalle de 5 s, et sans dernier evenement.
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(rx.try_recv().is_err());
    }
}

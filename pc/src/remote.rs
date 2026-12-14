// SPDX-License-Identifier: GPL-3.0-or-later
//! The link to the EQcall app on the phone: it shows what the PC is doing and
//! presses the same four controls the window has.

use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{adb, shortcuts::Action};

const PHONE_APP: &str = "com.eqq.eqcall";

/// A secret only this PC and the paired phone know. `RandomState` takes its
/// keys from the system's random numbers.
pub(crate) fn token() -> String {
    let random = || RandomState::new().hash_one(Instant::now());
    format!("{:016x}{:016x}", random(), random())
}

/// The phone's end of the `adb reverse` that leads to `pc_port`.
fn phone_port(list: &str, pc_port: u16) -> Option<u16> {
    let ours = format!("tcp:{pc_port}");
    list.lines().find_map(|line| {
        let mut words = line.split_whitespace().skip(1);
        let phone = words.next()?.strip_prefix("tcp:")?.parse().ok()?;
        (words.next()? == ours).then_some(phone)
    })
}

fn command(word: &str) -> Option<Action> {
    match word {
        "mic" => Some(Action::Mic),
        "friends" => Some(Action::Friends),
        "music" => Some(Action::Music),
        "party" => Some(Action::Party),
        _ => None,
    }
}

/// Answers the phone app on `listener`. Only the holder of `token` is heard.
fn serve(
    listener: TcpListener,
    token: String,
    clients: Arc<AtomicUsize>,
    state: impl Fn() -> String + Clone + Send + 'static,
    run: impl Fn(Action) + Clone + Send + 'static,
) {
    std::thread::spawn(move || {
        for link in listener.incoming().flatten() {
            let (token, clients, state, run) = (token.clone(), clients.clone(), state.clone(), run.clone());
            std::thread::spawn(move || talk(link, &token, &clients, state, run));
        }
    });
}

fn talk(
    link: TcpStream,
    token: &str,
    clients: &AtomicUsize,
    state: impl Fn() -> String + Send + 'static,
    run: impl Fn(Action),
) {
    let _ = link.set_read_timeout(Some(Duration::from_secs(5)));
    let Ok(mut out) = link.try_clone() else { return };
    // A stranger must not make us hold a long line.
    let mut lines = BufReader::new(link);
    let mut first = String::new();
    if (&mut lines).take(64).read_line(&mut first).is_err() || first.trim_end() != token {
        return;
    }
    let _ = lines.get_ref().set_read_timeout(None);
    clients.fetch_add(1, Ordering::SeqCst);

    // Sends the state when it changes, and every 2 seconds so a dead link is noticed.
    std::thread::spawn(move || {
        let (mut last, mut sent) = (String::new(), Instant::now());
        loop {
            let now = state();
            if now != last || sent.elapsed() > Duration::from_secs(2) {
                if writeln!(out, "{now}").is_err() {
                    break;
                }
                (last, sent) = (now, Instant::now());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = out.shutdown(Shutdown::Both);
    });

    for line in (&mut lines).lines() {
        let Ok(line) = line else { break };
        if let Some(action) = command(&line) {
            run(action);
        }
    }
    let _ = lines.get_ref().shutdown(Shutdown::Both);
    clients.fetch_sub(1, Ordering::SeqCst);
}

struct Paired {
    port: u16,
    token: String,
    clients: Arc<AtomicUsize>,
}

/// The phones that have the EQcall app, and the door each one knocks on.
#[derive(Default)]
pub struct Links(HashMap<String, Paired>);

impl Links {
    /// Call every few seconds: links any phone with the app that isn't connected.
    pub fn tend(
        &mut self,
        phones: &[adb::Phone],
        state: impl Fn() -> String + Clone + Send + 'static,
        run: impl Fn(&str, Action) + Clone + Send + 'static,
    ) {
        let mut models = Vec::new();
        for phone in phones {
            // One phone can show up twice, over USB and Wi-Fi: USB comes first.
            if models.contains(&&phone.model) {
                continue;
            }
            models.push(&phone.model);
            // A phone that just left is tried again on the next round.
            let _ = self.pair(&phone.serial, state.clone(), run.clone());
        }
    }

    fn pair(
        &mut self,
        serial: &str,
        state: impl Fn() -> String + Clone + Send + 'static,
        run: impl Fn(&str, Action) + Clone + Send + 'static,
    ) -> Result<(), String> {
        let on = Some(serial);
        if self.0.get(serial).is_some_and(|p| p.clients.load(Ordering::SeqCst) > 0) {
            return Ok(());
        }
        if !adb::run(on, &["shell", "pm", "list", "packages", PHONE_APP])?.contains(PHONE_APP) {
            return Ok(());
        }
        if !self.0.contains_key(serial) {
            let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let (token, clients) = (token(), Arc::new(AtomicUsize::new(0)));
            let phone = serial.to_owned();
            serve(listener, token.clone(), clients.clone(), state, move |a| run(&phone, a));
            self.0.insert(serial.to_owned(), Paired { port, token, clients });
        }
        let paired = &self.0[serial];
        let list = adb::run(on, &["reverse", "--list"])?;
        let phone_port = match phone_port(&list, paired.port) {
            Some(port) => port,
            None => adb::run(on, &["reverse", "tcp:0", &format!("tcp:{}", paired.port)])?
                .trim()
                .parse()
                .map_err(|_| "adb gave no port")?,
        };
        // Only adb's shell holds DUMP, which the app's receiver asks for.
        let to = format!("{PHONE_APP}/.Pair");
        adb::run(on, &["shell", "am", "broadcast", "-f", "0x20", "-n", &to, "--ei", "port",
            &phone_port.to_string(), "--es", "token", &paired.token])?;
        Ok(())
    }

    /// Takes the reverses off the phones when EQcall closes.
    pub fn drop_all(&mut self) {
        for (serial, paired) in self.0.drain() {
            let on = Some(serial.as_str());
            let Ok(list) = adb::run(on, &["reverse", "--list"]) else { continue };
            if let Some(port) = phone_port(&list, paired.port) {
                let _ = adb::run(on, &["reverse", "--remove", &format!("tcp:{port}")]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn server() -> (u16, mpsc::Receiver<Action>, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (send, got) = mpsc::channel();
        let clients = Arc::new(AtomicUsize::new(0));
        serve(listener, "secret".into(), clients.clone(), || "live 1 0 0".into(), move |a| send.send(a).unwrap());
        (port, got, clients)
    }

    #[test]
    fn the_right_token_gets_state_and_runs_commands() {
        let (port, got, _) = server();
        let mut link = TcpStream::connect(("127.0.0.1", port)).unwrap();
        link.write_all(b"secret\nmic\nnonsense\nparty\n").unwrap();
        let mut line = String::new();
        BufReader::new(&link).read_line(&mut line).unwrap();
        assert_eq!(line, "live 1 0 0\n");
        let wait = Duration::from_secs(2);
        assert_eq!(got.recv_timeout(wait).unwrap(), Action::Mic);
        assert_eq!(got.recv_timeout(wait).unwrap(), Action::Party);
    }

    #[test]
    fn a_wrong_token_is_hung_up_on() {
        let (port, got, clients) = server();
        let mut link = TcpStream::connect(("127.0.0.1", port)).unwrap();
        link.write_all(b"guess\nmic\n").unwrap();
        let mut line = String::new();
        assert!(matches!(BufReader::new(&link).read_line(&mut line), Ok(0) | Err(_)));
        assert!(got.recv_timeout(Duration::from_millis(300)).is_err());
        assert_eq!(clients.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn finds_the_phone_port_of_our_reverse() {
        let list = "UsbFfs tcp:4000 tcp:1111\nUsbFfs tcp:38211 tcp:5000\n";
        assert_eq!(phone_port(list, 5000), Some(38211));
        assert_eq!(phone_port(list, 500), None);
    }

    #[test]
    fn tokens_differ() {
        let (a, b) = (token(), token());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }
}

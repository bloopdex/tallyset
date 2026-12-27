//! Wake-ups for parked long polls: one watch channel per (application, environment).

use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::watch;

#[derive(Default)]
pub struct Notifier {
    channels: Mutex<HashMap<(i64, i64), watch::Sender<u64>>>,
}

impl Notifier {
    pub fn subscribe(&self, app: i64, env: i64) -> watch::Receiver<u64> {
        let mut map = self.channels.lock().expect("notifier mutex");
        map.entry((app, env)).or_insert_with(|| watch::channel(0).0).subscribe()
    }

    /// Something that can change a consumer's desired version changed.
    pub fn bump(&self, app: i64, env: i64) {
        let map = self.channels.lock().expect("notifier mutex");
        if let Some(tx) = map.get(&(app, env)) {
            tx.send_modify(|v| *v += 1);
        }
    }
}

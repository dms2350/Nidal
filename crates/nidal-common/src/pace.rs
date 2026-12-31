//! Límite de velocidad de una copia.

use std::time::Duration;

use tokio::time::{Instant, sleep_until};

/// Bytes por segundo como mucho; `None`, sin límite.
pub type Limit = Option<u64>;

/// Reparte una copia en el tiempo para que no pase de su límite. Lo que no se usó no se recupera
/// después de golpe.
pub struct Pace {
    limit: Limit,
    next: Instant,
}

impl Pace {
    pub fn new(limit: Limit) -> Self {
        Pace {
            limit: limit.filter(|l| *l > 0),
            next: Instant::now(),
        }
    }

    /// Espera lo que tocan `bytes` más.
    pub async fn spend(&mut self, bytes: usize) {
        let Some(limit) = self.limit else { return };
        let took = Duration::from_secs_f64(bytes as f64 / limit as f64);
        self.next = self.next.max(Instant::now()) + took;
        sleep_until(self.next).await;
    }
}

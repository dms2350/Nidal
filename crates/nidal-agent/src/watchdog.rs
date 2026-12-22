//! Watchdog del host (`docs/fase36-plan.md`): si nadie lo renueva a tiempo, el host se reinicia.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::PathBuf;

use anyhow::{Context, bail};
use nidal_common::WatchdogState;

/// Con los 60 s de `FENCE_AFTER`, el host se reinicia antes de los 120 s del control.
const TIMEOUT_SECS: libc::c_int = 40;
/// El controlador puede redondear el plazo; con más de esto ya no llegaría a tiempo.
const MAX_TIMEOUT_SECS: libc::c_int = 50;

// De linux/watchdog.h: el crate libc no las trae.
const WDIOC_SETOPTIONS: libc::Ioctl = 0x8004_5704;
const WDIOC_KEEPALIVE: libc::Ioctl = 0x8004_5705;
const WDIOC_SETTIMEOUT: libc::Ioctl = 0xC004_5706;
const WDIOS_DISABLECARD: libc::c_int = 1;

fn ioctl(dev: &File, req: libc::Ioctl, mut arg: libc::c_int) -> io::Result<libc::c_int> {
    // SAFETY: las tres órdenes leen o escriben un único int, y `arg` vive toda la llamada.
    match unsafe { libc::ioctl(dev.as_raw_fd(), req, &mut arg) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(arg),
    }
}

pub struct Watchdog {
    path: PathBuf,
    /// Abierto = contando. Si el proceso muere, el kernel no lo para.
    dev: Option<File>,
    /// Ya se avisó de que no se puede usar (se reintenta en cada vuelta).
    warned: bool,
}

impl Watchdog {
    pub fn new(path: PathBuf) -> Self {
        Watchdog {
            path,
            dev: None,
            warned: false,
        }
    }

    /// Empieza a contar, si no lo hacía ya.
    pub fn arm(&mut self) {
        if self.dev.is_some() {
            return;
        }
        match self.open() {
            Ok(dev) => {
                tracing::info!("watchdog {} en marcha", self.path.display());
                (self.dev, self.warned) = (Some(dev), false);
            }
            Err(e) if !self.warned => {
                tracing::error!("VMs HA sin watchdog: {e:#}");
                self.warned = true;
            }
            Err(_) => {}
        }
    }

    fn open(&self) -> anyhow::Result<File> {
        let dev = File::options()
            .write(true)
            .open(&self.path)
            .with_context(|| format!("no se pudo abrir {}", self.path.display()))?;
        let set = ioctl(&dev, WDIOC_SETTIMEOUT, TIMEOUT_SECS);
        if !matches!(set, Ok(1..=MAX_TIMEOUT_SECS)) {
            // Abrirlo ya lo puso en marcha.
            let _ = ioctl(&dev, WDIOC_SETOPTIONS, WDIOS_DISABLECARD);
            bail!(
                "{} no admite un plazo de {TIMEOUT_SECS} s: {set:?}",
                self.path.display()
            );
        }
        Ok(dev)
    }

    /// Vuelve a empezar la cuenta.
    pub fn pet(&self) {
        if let Some(dev) = &self.dev
            && let Err(e) = ioctl(dev, WDIOC_KEEPALIVE, 0)
        {
            tracing::error!("no se pudo renovar el watchdog: {e}");
        }
    }

    /// Lo para. Un kernel con `nowayout` no deja: entonces lo renueva y sigue abierto.
    pub fn disarm(&mut self) {
        let Some(dev) = &self.dev else { return };
        match ioctl(dev, WDIOC_SETOPTIONS, WDIOS_DISABLECARD) {
            Ok(_) => {
                tracing::info!("watchdog {} parado", self.path.display());
                self.dev = None;
            }
            Err(_) => self.pet(),
        }
    }

    pub fn armed(&self) -> bool {
        self.dev.is_some()
    }

    pub fn state(&self) -> WatchdogState {
        if self.armed() {
            WatchdogState::Armed
        } else if self.warned || !self.path.exists() {
            WatchdogState::Failed
        } else {
            WatchdogState::Idle
        }
    }
}

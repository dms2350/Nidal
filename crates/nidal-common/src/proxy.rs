//! Proxy HTTP de salida a internet (docs/fase60-plan.md). Uno por proceso: el control lo lee de la base de
//! datos y se lo da a cada nodo.

use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::is_public_ip;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Proxy {
    /// `http://servidor:puerto`.
    pub address: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
}

/// Sin la contraseña, que si no acabaría en los registros.
impl std::fmt::Debug for Proxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.address.fmt(f)
    }
}

impl Proxy {
    /// Con el usuario y la contraseña dentro, para dársela a otro programa: no enseñarla.
    pub fn url(&self) -> Result<String, url::ParseError> {
        let mut url = Url::parse(&self.address)?;
        if !self.username.is_empty() {
            // Solo fallan en una URL sin servidor.
            let _ = url.set_username(&self.username);
            let _ = url.set_password(Some(&self.password));
        }
        Ok(url.into())
    }
}

static CURRENT: RwLock<Option<Proxy>> = RwLock::new(None);

pub fn set_proxy(proxy: Option<Proxy>) {
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = proxy;
}

pub fn proxy() -> Option<Proxy> {
    CURRENT.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// El proxy para ir a `url`, una dirección que puso el administrador: a la red local se va directo. Un nombre
/// que aquí no se conoce se deja al proxy.
pub async fn proxy_for(url: &str) -> Option<Proxy> {
    let proxy = proxy()?;
    let url = Url::parse(url).ok()?;
    let host = url.host_str()?.trim_matches(['[', ']']);
    match tokio::net::lookup_host((host, 0)).await {
        Ok(mut found) => found.all(|a| is_public_ip(a.ip())).then_some(proxy),
        Err(_) => Some(proxy),
    }
}

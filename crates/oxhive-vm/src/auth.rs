//! Usuario administrador, sesiones y límite de intentos de acceso.

use crate::tasks::now;
use anyhow::{Context, Result, anyhow, bail};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const USER: &str = "admin";
pub const SESSION_SECS: u64 = 12 * 3600;
const MAX_FAILURES: u32 = 8;
const WINDOW_SECS: u64 = 300;

pub struct Auth {
    hash: String,
    sessions: Mutex<HashMap<String, u64>>,
    failures: Mutex<HashMap<IpAddr, (u32, u64)>>,
}

pub enum Login {
    Ok(String),
    Denied,
    TooMany,
}

pub fn random_hex(bytes: usize) -> Result<String> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| anyhow!("sin aleatoriedad del sistema: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn hash_file(data: &Path) -> PathBuf {
    data.join("admin.hash")
}

pub fn set_password(data: &Path, password: &str) -> Result<()> {
    if password.chars().count() < 10 {
        bail!("la contraseña debe tener al menos 10 caracteres");
    }
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| anyhow!("{e}"))?;
    let salt = SaltString::encode_b64(&salt).map_err(|e| anyhow!("{e}"))?;
    let hash = Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| anyhow!("{e}"))?;
    crate::manager::write_atomic(&hash_file(data), hash.to_string().as_bytes())
}

impl Auth {
    /// Carga la contraseña. En el primer arranque genera una y la devuelve para mostrarla.
    pub fn load(data: &Path) -> Result<(Self, Option<String>)> {
        let file = hash_file(data);
        let generated = if file.exists() {
            None
        } else {
            let p = random_hex(10)?;
            set_password(data, &p)?;
            Some(p)
        };
        let hash = std::fs::read_to_string(&file).context("no se pudo leer admin.hash")?;
        PasswordHash::new(&hash).map_err(|e| anyhow!("admin.hash está dañado: {e}"))?;
        Ok((Self { hash, sessions: Default::default(), failures: Default::default() }, generated))
    }

    /// Costosa a propósito (Argon2): llamar desde `spawn_blocking`.
    pub fn login(&self, ip: IpAddr, user: &str, password: &str) -> Result<Login> {
        {
            // El intento se cuenta antes de verificar para que las peticiones paralelas no salten el límite.
            let mut f = self.failures.lock().unwrap();
            f.retain(|_, (_, since)| now() < *since + WINDOW_SECS);
            let e = f.entry(ip).or_insert((0, now()));
            if e.0 >= MAX_FAILURES {
                return Ok(Login::TooMany);
            }
            e.0 += 1;
        }
        let parsed = PasswordHash::new(&self.hash).map_err(|e| anyhow!("{e}"))?;
        let ok = Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok();
        if !ok || user != USER {
            return Ok(Login::Denied);
        }
        self.failures.lock().unwrap().remove(&ip);
        let token = random_hex(32)?;
        let mut s = self.sessions.lock().unwrap();
        s.retain(|_, exp| *exp > now());
        s.insert(token.clone(), now() + SESSION_SECS);
        Ok(Login::Ok(token))
    }

    pub fn valid(&self, token: &str) -> bool {
        self.sessions.lock().unwrap().get(token).is_some_and(|exp| *exp > now())
    }

    pub fn logout(&self, token: &str) {
        self.sessions.lock().unwrap().remove(token);
    }
}

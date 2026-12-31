//! `--sign-in`, `--sign-out` and `--who`: the BYOND account to play with. Only here is a password asked for; it is used once and kept nowhere.
use byond_protocol::{account::{self, Key}, hub::{self, Voucher}};
use std::{io::{self, BufRead, Write}, path::PathBuf, process::Command};

fn folder() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share/ss13-client")
}

fn file() -> PathBuf {
    folder().join("account")
}

/// SS13_HUB: another address, for tests.
fn address() -> String {
    std::env::var("SS13_HUB").unwrap_or_else(|_| hub::ADDRESS.into())
}

/// Who signed in here, if anybody did.
pub fn signed_in() -> Option<Voucher> {
    match Key::load(&file()) {
        Ok(key) => Some(Voucher { key, hub: address() }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            eprintln!("play: {}: {e}; playing as a guest", file().display());
            None
        }
    }
}

/// Without showing it. `stty` works on what we read from, and fails if that is no terminal: then nothing is shown anyway.
fn hidden() -> io::Result<String> {
    let echo = |on: &str| Command::new("stty").arg(on).stderr(std::process::Stdio::null()).status();
    let _ = echo("-echo");
    let mut s = String::new();
    let got = io::stdin().lock().read_line(&mut s);
    let _ = echo("echo");
    eprintln!();
    got.map(|_| s.trim_end_matches(['\r', '\n']).to_string())
}

fn sign_in(name: Option<&String>) -> Result<String, Box<dyn std::error::Error>> {
    eprintln!("Signing in to BYOND, the way its own client does. The connection is not encrypted, so use a password you use nowhere else.");
    let ask = |what: &str| eprint!("{what}: ");
    let name = match name {
        Some(n) => n.clone(),
        None => {
            ask("BYOND name");
            io::stderr().flush()?;
            let mut s = String::new();
            io::stdin().lock().read_line(&mut s)?;
            s.trim().to_string()
        }
    };
    ask("Password (not shown)");
    let password = hidden()?;
    if name.is_empty() || password.is_empty() {
        return Err("a name and a password are needed".into());
    }
    // As with the computer's number: drawn once.
    let kept = folder().join("installation");
    let installation = match std::fs::read_to_string(&kept) {
        Ok(s) if s.trim().len() == 24 => s.trim().to_string(),
        _ => {
            let new = hub::installation()?;
            account::private(&kept, &new)?;
            new
        }
    };
    let key = hub::sign_in(&address(), &name, &password, &installation)?;
    key.save(&file())?;
    Ok(format!("Signed in as {}. Servers will see that name from now on; --guest plays without it.", key.name))
}

pub fn main(args: &[String]) -> bool {
    let done = match args {
        [a, rest @ ..] if a == "--sign-in" => sign_in(rest.first()),
        [a] if a == "--sign-out" => match std::fs::remove_file(file()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok("Signed out.".into()),
        },
        [a] if a == "--who" => Ok(signed_in().map_or("Nobody is signed in; you play as a guest.".into(), |v| format!("Signed in as {}.", v.key.name))),
        _ => return false,
    };
    match done {
        Ok(s) => println!("{s}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1)
        }
    }
    true
}

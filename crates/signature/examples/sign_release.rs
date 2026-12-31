//! Signs releases. release.yml does it; "new" is for the author of the program.
//! Without a terminal the password is read from the standard input.
//!   sign_release new <key file>                 makes a key, asks for a password for it
//!   sign_release sign <key file> SHA256SUMS.txt  writes SHA256SUMS.txt.sig next to it
//!   sign_release check SHA256SUMS.txt            the signature and the files next to the list

use std::io::{BufRead as _, IsTerminal as _};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::{Aead as _, KeyInit as _};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use likes_signature::{SUMS, is_signed, keys};
use ring::rand::{SecureRandom as _, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use sha2::{Digest as _, Sha256};

const HEADER: &str = "likes-sync release key 1";
const SALT: usize = 16;
const NONCE: usize = 12;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["new", key] => new(Path::new(key)),
        ["sign", key, sums] => sign(Path::new(key), Path::new(sums)),
        ["check", sums] => check(Path::new(sums)),
        _ => bail!("sign_release new <key file> | sign <key file> {SUMS} | check {SUMS}"),
    }
}

fn password(repeat: bool) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        return Ok(line.trim_end_matches(['\r', '\n']).into());
    }
    let password = rpassword::prompt_password("Password of the key: ")?;
    if repeat {
        ensure!(rpassword::prompt_password("Once more: ")? == password, "they differ");
    }
    Ok(password)
}

fn cipher(password: &str, salt: &[u8]) -> Result<ChaCha20Poly1305> {
    // 256 MB and a second or so for every guess
    let params = argon2::Params::new(256 << 10, 4, 1, Some(32)).map_err(anyhow::Error::msg)?;
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut key = [0; 32];
    argon.hash_password_into(password.as_bytes(), salt, &mut key).map_err(anyhow::Error::msg)?;
    Ok(ChaCha20Poly1305::new(Key::from_slice(&key)))
}

fn new(file: &Path) -> Result<()> {
    ensure!(!file.exists(), "{} exists already", file.display());
    let password = password(true)?;
    ensure!(password.chars().count() >= 12, "at least 12 characters");
    let random = SystemRandom::new();
    let made = Ed25519KeyPair::generate_pkcs8(&random).ok().context("no key")?;
    let mut open = [0; SALT + NONCE];
    random.fill(&mut open).ok().context("no random numbers")?;
    let (salt, nonce) = open.split_at(SALT);
    let hidden = cipher(&password, salt)?.encrypt(Nonce::from_slice(nonce), made.as_ref());
    let hidden = hidden.ok().context("encryption")?;
    let all = [&open[..], &hidden[..]].concat();
    std::fs::write(file, format!("{HEADER}\n{}\n", STANDARD.encode(all)))?;
    println!("The key is in {}. Keep a copy of it and the password:", file.display());
    println!("without them no update can reach the programs people have.");
    println!("Add this line to crates/signature/update-keys.txt:");
    println!("{}", STANDARD.encode(read(file, &password)?.public_key().as_ref()));
    Ok(())
}

fn read(file: &Path, password: &str) -> Result<Ed25519KeyPair> {
    let text = std::fs::read_to_string(file)?;
    let line = text.strip_prefix(HEADER).context("not a key file")?;
    let all = STANDARD.decode(line.trim())?;
    ensure!(all.len() > SALT + NONCE, "not a key file");
    let (salt, rest) = all.split_at(SALT);
    let (nonce, hidden) = rest.split_at(NONCE);
    let key = cipher(password, salt)?.decrypt(Nonce::from_slice(nonce), hidden);
    let key = key.ok().context("wrong password")?;
    Ed25519KeyPair::from_pkcs8(&key).ok().context("not a key")
}

/// Every file in the list is next to it and has its checksum.
fn check_files(sums: &Path) -> Result<Vec<u8>> {
    let list = std::fs::read(sums)?;
    let mut count = 0;
    for line in std::str::from_utf8(&list)?.lines() {
        let (sum, name) = line.split_once(' ').context("not a list of checksums")?;
        let name = name.trim_start_matches([' ', '*']);
        let path = sums.with_file_name(name);
        let file = std::fs::read(&path).with_context(|| path.display().to_string())?;
        let found: String = Sha256::digest(&file).iter().map(|b| format!("{b:02x}")).collect();
        ensure!(found == sum, "{name} has another checksum");
        println!("ok  {name}");
        count += 1;
    }
    ensure!(count > 0, "the list is empty");
    Ok(list)
}

fn sign(key: &Path, sums: &Path) -> Result<()> {
    let list = check_files(sums)?;
    let pair = read(key, &password(false)?)?;
    let trusted = keys().iter().any(|k| k == pair.public_key().as_ref());
    ensure!(trusted, "this key is not in update-keys.txt: no program would accept the signature");
    let file = format!("{}.sig", sums.display());
    std::fs::write(&file, STANDARD.encode(pair.sign(&list)) + "\n")?;
    println!("signed: {file}");
    Ok(())
}

fn check(sums: &Path) -> Result<()> {
    let list = check_files(sums)?;
    let signature = std::fs::read_to_string(format!("{}.sig", sums.display()))?;
    ensure!(is_signed(&list, &signature, &keys()), "wrong signature");
    println!("the signature is right");
    Ok(())
}

//! The account secrets, kept in the desktop keyring. Every call can block on an unlock prompt.

use tapo_stream::AccountSecret;
use tapo_stream::cloud::Account;

const SERVICE: &str = "be.valuya.Judas";
/// Opens the camera on the local network.
const ACCOUNT: &str = "tp-link-account";
/// Reads the events in TP-Link's cloud.
const SESSION: &str = "tp-link-session";

fn read(name: &str) -> keyring::Result<Option<String>> {
    match keyring::Entry::new(SERVICE, name)?.get_password() {
        Ok(text) => Ok(Some(text)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error),
    }
}

fn write(name: &str, text: &str) -> keyring::Result<()> {
    keyring::Entry::new(SERVICE, name)?.set_password(text)
}

pub fn load() -> keyring::Result<Option<AccountSecret>> {
    Ok(read(ACCOUNT)?.and_then(|text| AccountSecret::parse(&text)))
}

pub fn store(secret: &AccountSecret) -> keyring::Result<()> {
    write(ACCOUNT, &secret.serialize())
}

pub fn load_session() -> keyring::Result<Option<Account>> {
    Ok(read(SESSION)?.and_then(|text| Account::parse(&text)))
}

pub fn store_session(account: &Account) -> keyring::Result<()> {
    write(SESSION, &account.serialize())
}

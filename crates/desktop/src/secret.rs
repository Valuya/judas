//! The account secret, kept in the desktop keyring. Every call can block on an unlock prompt.

use tapo_stream::AccountSecret;

const SERVICE: &str = "be.valuya.Poulailler";
const ACCOUNT: &str = "tp-link-account";

fn entry() -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, ACCOUNT)
}

pub fn load() -> Result<Option<AccountSecret>, keyring::Error> {
    match entry()?.get_password() {
        Ok(text) => Ok(AccountSecret::parse(&text)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn store(secret: &AccountSecret) -> keyring::Result<()> {
    entry()?.set_password(&secret.serialize())
}

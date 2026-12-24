//! The country of this computer, that TP-Link needs to find the servers of an account.

use std::fs;
use std::path::Path;

const TIME_ZONE: &str = "/etc/localtime";
const ZONE_COUNTRIES: &str = "/usr/share/zoneinfo/zone.tab";
const FALLBACK: &str = "US";

/// The two-letter code of the country the time zone belongs to: the interface language says
/// little about where someone lives.
pub fn current() -> String {
    find().unwrap_or_else(|| FALLBACK.to_owned())
}

fn find() -> Option<String> {
    let zone = fs::canonicalize(TIME_ZONE).ok()?;
    of_zone(&zone, &fs::read_to_string(ZONE_COUNTRIES).ok()?)
}

fn of_zone(zone: &Path, countries: &str) -> Option<String> {
    countries
        .lines()
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| {
            let mut columns = line.split('\t');
            let (country, name) = (columns.next()?, columns.nth(1)?);
            zone.ends_with(name).then(|| country.to_owned())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_country_of_a_zone() {
        let countries =
            "# comment\nBE\t+5050+00420\tEurope/Brussels\nFR\t+4852+00220\tEurope/Paris\n";
        let country = |zone| of_zone(Path::new(zone), countries);
        assert_eq!(
            country("/usr/share/zoneinfo/Europe/Brussels").as_deref(),
            Some("BE")
        );
        assert_eq!(country("/usr/share/zoneinfo/Etc/UTC"), None);
    }
}

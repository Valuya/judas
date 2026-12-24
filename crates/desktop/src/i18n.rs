//! Interface language: English, or French when the system asks for it.

use std::sync::OnceLock;

fn is_french() -> bool {
    static IS_FRENCH: OnceLock<bool> = OnceLock::new();
    *IS_FRENCH.get_or_init(|| {
        // Same precedence as gettext.
        ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|variable| std::env::var(variable).ok())
            .find(|value| !value.is_empty())
            .is_some_and(|value| value.starts_with("fr"))
    })
}

/// The interface text for `english` in the user's language.
pub fn tr(english: &'static str) -> &'static str {
    if !is_french() {
        return english;
    }
    FRENCH
        .iter()
        .find(|(source, _)| *source == english)
        .map_or(english, |(_, french)| french)
}

const FRENCH: &[(&str, &str)] = &[
    ("Henhouse", "Poulailler"),
    ("Sign in to the camera", "Connexion à la caméra"),
    (
        "Use the password of your TP-Link account, the one of the Tapo app. Only its fingerprint is kept, in the system keyring.",
        "Utilise le mot de passe de ton compte TP-Link, celui de l'app Tapo. Seule son empreinte est gardée, dans le trousseau du système.",
    ),
    ("TP-Link account password", "Mot de passe du compte TP-Link"),
    (
        "Camera address (optional)",
        "Adresse de la caméra (facultatif)",
    ),
    ("Watch", "Regarder"),
    (
        "The camera refused this password",
        "La caméra a refusé ce mot de passe",
    ),
    (
        "Check the password. If it is right, turn on “Third-Party Compatibility” in the Tapo app: Me, Third-Party Services.",
        "Vérifie le mot de passe. S'il est bon, active « Compatibilité tierce » dans l'app Tapo : Moi, Services tiers.",
    ),
    (
        "This is not a network address",
        "Ce n'est pas une adresse réseau",
    ),
    ("Looking for the camera…", "Recherche de la caméra…"),
    (
        "It can take a moment to wake up.",
        "Elle peut mettre un moment à se réveiller.",
    ),
    ("Waiting for the picture…", "En attente de l'image…"),
    ("The camera sleeps", "La caméra dort"),
    (
        "It did not answer on this network. Opening it once in the Tapo app wakes it up.",
        "Elle n'a pas répondu sur ce réseau. L'ouvrir une fois dans l'app Tapo la réveille.",
    ),
    ("The live view stopped", "Le direct s'est arrêté"),
    ("Paused", "En pause"),
    (
        "The camera saves its battery meanwhile.",
        "La caméra économise sa batterie en attendant.",
    ),
    ("Paused after 5 minutes", "En pause après 5 minutes"),
    ("Pause", "Pause"),
    ("Sound", "Son"),
    ("High definition", "Haute définition"),
    ("Take a picture", "Prendre une photo"),
    ("Record", "Enregistrer"),
    ("Full screen", "Plein écran"),
    ("Menu", "Menu"),
    (
        "Pause after 5 minutes to save the battery",
        "Pause après 5 minutes pour la batterie",
    ),
    (
        "Change password or address",
        "Changer de mot de passe ou d'adresse",
    ),
    ("Picture saved", "Photo enregistrée"),
    ("Video saved", "Vidéo enregistrée"),
    ("Saving the video…", "Enregistrement de la vidéo…"),
    ("Could not save", "Échec de l'enregistrement"),
    ("Open", "Ouvrir"),
    (
        "The keyring is not available",
        "Le trousseau n'est pas disponible",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every text given to `tr` in the interface has a translation.
    #[test]
    fn everything_is_translated() {
        let source = include_str!("window.rs");
        let texts = source
            .split("tr(")
            .skip(1)
            .filter_map(|rest| rest.trim_start().strip_prefix('"')?.split('"').next());
        for text in texts {
            assert!(FRENCH.iter().any(|(english, _)| *english == text), "{text}");
        }
    }
}

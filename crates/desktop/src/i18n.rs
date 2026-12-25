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
    ("Sign in to the camera", "Connexion à la caméra"),
    (
        "Use the email address and password of your Tapo app. The password itself is not kept: only its fingerprints and the TP-Link session are, in the system keyring.",
        "Utilise l'e-mail et le mot de passe de ton app Tapo. Le mot de passe lui-même n'est pas gardé : seules ses empreintes et la session TP-Link le sont, dans le trousseau du système.",
    ),
    ("TP-Link account email", "E-mail du compte TP-Link"),
    (
        "This is not an email address",
        "Ce n'est pas une adresse e-mail",
    ),
    (
        "TP-Link gave no access token: opened with the account password",
        "TP-Link n'a pas donné de jeton : ouvert avec le mot de passe du compte",
    ),
    (
        "Sign in with your email address again to receive the camera's events",
        "Reconnecte-toi avec ton e-mail pour recevoir les événements de la caméra",
    ),
    ("Movement", "Mouvement"),
    ("Animal", "Animal"),
    ("Person", "Personne"),
    ("Look", "Coup d'œil"),
    ("Note", "Note"),
    ("Journal", "Journal"),
    ("Search", "Rechercher"),
    ("Everything", "Tout"),
    ("Movements", "Mouvements"),
    ("Looks", "Coups d'œil"),
    ("Notes", "Notes"),
    ("Any date", "Toutes les dates"),
    ("Last 24 hours", "Dernières 24 heures"),
    ("Last 7 days", "7 derniers jours"),
    ("Last 30 days", "30 derniers jours"),
    ("Nothing found", "Rien trouvé"),
    ("Listen", "Écouter"),
    ("Newer", "Plus récents"),
    ("Older", "Plus anciens"),
    ("Refresh", "Actualiser"),
    ("battery", "batterie"),
    ("Verification code", "Code de vérification"),
    ("Signing in to TP-Link…", "Connexion à TP-Link…"),
    ("Missing file:", "Fichier manquant :"),
    (
        "TP-Link sent a code to the Tapo app on your phone.",
        "TP-Link a envoyé un code dans l'app Tapo de ton téléphone.",
    ),
    (
        "TP-Link sent you a code by email.",
        "TP-Link t'a envoyé un code par e-mail.",
    ),
    (
        "TP-Link sent you a code by text message.",
        "TP-Link t'a envoyé un code par SMS.",
    ),
    (
        "Open your authenticator app to get the code.",
        "Ouvre ton app d'authentification pour obtenir le code.",
    ),
    (
        "TP-Link refused the sign-in",
        "TP-Link a refusé la connexion",
    ),
    (
        "TP-Link does not know this email address.",
        "TP-Link ne connaît pas cette adresse e-mail.",
    ),
    (
        "Check the email address and the password.",
        "Vérifie l'e-mail et le mot de passe.",
    ),
    (
        "Too many attempts: the account is locked for a while.",
        "Trop d'essais : le compte est bloqué pour un moment.",
    ),
    (
        "Opened with the camera's access token",
        "Ouvert avec le jeton d'accès de la caméra",
    ),
    (
        "Opened with the account password",
        "Ouvert avec le mot de passe du compte",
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
        "Sign in with your email address too. Without it, the camera needs “Third-Party Compatibility”, in the Tapo app: Me, Third-Party Services.",
        "Connecte-toi aussi avec ton e-mail. Sans lui, la caméra demande la « Compatibilité tierce », dans l'app Tapo : Moi, Services tiers.",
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
        let source = [
            include_str!("window.rs"),
            include_str!("journal.rs"),
            include_str!("journal_view.rs"),
        ]
        .concat();
        let texts = source
            .split("tr(")
            .skip(1)
            .filter_map(|rest| rest.trim_start().strip_prefix('"')?.split('"').next());
        for text in texts {
            assert!(FRENCH.iter().any(|(english, _)| *english == text), "{text}");
        }
        for text in crate::journal_view::choices() {
            assert!(FRENCH.iter().any(|(english, _)| *english == text), "{text}");
        }
    }
}

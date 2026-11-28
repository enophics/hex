//! The Claw model catalog as the window shows it: loading it off the UI
//! thread, the notice when Claw isn't running or fails, and how a model
//! key is named, searched, and offered thinking variants.

use std::sync::mpsc::{Receiver, sync_channel};
use std::thread;
use std::time::Duration;

use crate::desktop::i18n::tr;
use crate::dictation::processor::ModelCatalog;

/// How often a stopped Claw service is looked for again while a pane
/// that needs it shows.
pub(crate) const CLAW_RETRY_INTERVAL: Duration = Duration::from_secs(60);
const MAX_CLAW_ERROR_BYTES: usize = 4 * 1024;
const CLAW_DOCS_URL: &str = "https://v2.claw.sc/";

pub(crate) enum ModelCatalogState {
    Loading,
    Loaded(ModelCatalog),
    /// No Claw service answers; Hex never starts one.
    NotRunning,
    Failed(String),
}

pub(crate) struct ClawUnavailableCopy {
    /// Why, in a few words, for beside a switch the user can't turn on.
    pub(crate) reason: &'static str,
    pub(crate) title: &'static str,
    pub(crate) description: &'static str,
    pub(crate) error: Option<String>,
    pub(crate) can_retry: bool,
    pub(crate) retry_label: &'static str,
    pub(crate) can_open_setup: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum ClawFeature {
    Transformation,
    /// Meetings › Settings › Summaries' model picker.
    MeetingSummary,
}

pub(crate) fn claw_unavailable_copy(
    state: &ModelCatalogState,
    feature: ClawFeature,
) -> Option<ClawUnavailableCopy> {
    let meeting = matches!(feature, ClawFeature::MeetingSummary);
    match state {
        ModelCatalogState::Loading => Some(ClawUnavailableCopy {
            reason: tr("Checking for Claw"),
            title: tr("Checking for Claw"),
            description: if meeting {
                tr("Summary models show once Hex connects to Claw.")
            } else {
                tr("Claw transformation will be available after Hex connects to Claw.")
            },
            error: None,
            can_retry: false,
            retry_label: tr("Retry"),
            can_open_setup: false,
        }),
        ModelCatalogState::NotRunning => Some(ClawUnavailableCopy {
            reason: tr("Claw isn't running"),
            title: tr("Claw isn't running"),
            description: if meeting {
                tr("Start Claw to choose a summary model. Hex keeps the saved one.")
            } else {
                tr("Install or start Claw to transform dictated text.")
            },
            error: None,
            can_retry: true,
            retry_label: tr("Check again"),
            can_open_setup: true,
        }),
        ModelCatalogState::Failed(error) => Some(ClawUnavailableCopy {
            reason: tr("Claw is unavailable"),
            title: tr("Claw is unavailable"),
            description: tr("Hex could not load the Claw model catalog."),
            error: Some(error.clone()),
            can_retry: true,
            retry_label: tr("Retry"),
            can_open_setup: false,
        }),
        ModelCatalogState::Loaded(_) => None,
    }
}

fn bounded_claw_error(error: &str) -> String {
    if error.len() <= MAX_CLAW_ERROR_BYTES {
        return error.into();
    }
    let mut end = MAX_CLAW_ERROR_BYTES;
    while !error.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &error[..end])
}

pub(crate) fn start_model_catalog_load() -> Receiver<ModelCatalogState> {
    let (sender, receiver) = sync_channel(1);
    thread::spawn(move || {
        let state = match crate::dictation::processor::load_model_catalog() {
            Ok(Some(catalog)) => ModelCatalogState::Loaded(catalog),
            Ok(None) => ModelCatalogState::NotRunning,
            Err(error) => {
                let error = bounded_claw_error(&error.to_string());
                tracing::warn!(%error, "could not load Claw model catalog");
                ModelCatalogState::Failed(error)
            }
        };
        let _ = sender.send(state);
    });
    receiver
}

pub(crate) fn open_url(url: &str) -> color_eyre::eyre::Result<()> {
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(url).status()?;
    #[cfg(target_os = "linux")]
    let status = std::process::Command::new("xdg-open").arg(url).status()?;
    #[cfg(target_os = "windows")]
    let status = crate::desktop::background_process::command("rundll32")
        .arg("url.dll,FileProtocolHandler")
        .arg(url)
        .status()?;
    if !status.success() {
        return Err(color_eyre::eyre::eyre!("open failed for {url}: {status}"));
    }
    Ok(())
}

pub(crate) fn open_claw_docs() {
    if let Err(error) = open_url(CLAW_DOCS_URL) {
        tracing::error!(%error, "could not open the Claw documentation");
    }
}

/// What an unset model key gets, for the row's badge and the picker's first
/// entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ModelDefault {
    /// Hex's own ranked pick, which Claw would not choose by itself.
    Automatic,
    /// Claw's own default model.
    Claw,
}

pub(crate) struct ModelPresentation {
    pub(crate) name: String,
    pub(crate) provider: String,
    /// Why the row shows `name` when the mode names no model; `None` when the
    /// mode names its own.
    pub(crate) default: Option<ModelDefault>,
    #[cfg(test)]
    key: String,
}

pub(crate) fn model_presentation(
    catalog: &ModelCatalogState,
    selected_key: Option<&str>,
) -> Option<ModelPresentation> {
    let ModelCatalogState::Loaded(catalog) = catalog else {
        return selected_key.map(fallback_model_presentation);
    };
    let is_default = selected_key.is_none();
    let default = is_default.then_some(if catalog.automatic_default() {
        ModelDefault::Automatic
    } else {
        ModelDefault::Claw
    });
    let key = selected_key.or(catalog.default_key.as_deref())?;
    let choice = catalog.models.iter().find(|choice| choice.key == key);
    let name = choice
        .map(|choice| choice.name.clone())
        .or_else(|| is_default.then(|| catalog.default_name.clone()).flatten())
        .unwrap_or_else(|| model_id(key).to_owned());
    let provider = choice
        .map(|choice| provider_label(&choice.provider))
        .unwrap_or_else(|| {
            provider_label(key.split_once('/').map_or(key, |(provider, _)| provider))
        });
    Some(ModelPresentation {
        name,
        provider,
        default,
        #[cfg(test)]
        key: key.to_owned(),
    })
}

pub(crate) fn model_variants(catalog: &ModelCatalog, selected_key: Option<&str>) -> Vec<String> {
    selected_key
        .or(catalog.default_key.as_deref())
        .and_then(|key| catalog.models.iter().find(|choice| choice.key == key))
        .map_or_else(Vec::new, |choice| choice.variants.clone())
}

fn fallback_model_presentation(key: &str) -> ModelPresentation {
    let provider = key.split_once('/').map_or(key, |(provider, _)| provider);
    ModelPresentation {
        name: model_id(key).to_owned(),
        provider: provider_label(provider),
        default: None,
        #[cfg(test)]
        key: key.to_owned(),
    }
}

fn model_id(key: &str) -> &str {
    key.split_once('/').map_or(key, |(_, model)| model)
}

pub(crate) fn provider_label(provider: &str) -> String {
    if provider.eq_ignore_ascii_case("claw") {
        return "Claw".into();
    }
    provider
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut characters = part.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(characters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictation::processor::ModelChoice;

    fn example_choice(variants: Vec<String>) -> ModelChoice {
        ModelChoice {
            key: "claw/example-rewrite".into(),
            name: "Example Rewrite".into(),
            provider: "claw".into(),
            variants,
        }
    }

    fn ranked_choice() -> ModelChoice {
        ModelChoice {
            key: "anthropic/claude-haiku-4-5".into(),
            name: "Claude Haiku 4.5".into(),
            provider: "anthropic".into(),
            variants: Vec::new(),
        }
    }

    #[test]
    fn selected_model_presents_provider_name_and_resolved_key() {
        let catalog = ModelCatalogState::Loaded(ModelCatalog {
            models: vec![example_choice(Vec::new())],
            default_key: Some("claw/example-rewrite".into()),
            default_name: Some("Example Rewrite".into()),
            default_variant: None,
        });

        let selected = model_presentation(&catalog, Some("claw/example-rewrite")).unwrap();
        assert_eq!(selected.name, "Example Rewrite");
        assert_eq!(selected.provider, "Claw");
        assert_eq!(selected.key, "claw/example-rewrite");
        assert_eq!(selected.default, None);

        let default = model_presentation(&catalog, None).unwrap();
        assert_eq!(default.default, Some(ModelDefault::Claw));
    }

    /// An unset model is Hex's ranked pick whenever the catalog lists one, and
    /// the row must not call that Claw's default.
    #[test]
    fn an_unset_model_on_a_ranked_catalog_is_automatic() {
        let catalog = ModelCatalogState::Loaded(ModelCatalog {
            models: vec![ranked_choice(), example_choice(Vec::new())],
            default_key: Some("anthropic/claude-haiku-4-5".into()),
            default_name: Some("Claude Haiku 4.5".into()),
            default_variant: None,
        });

        let automatic = model_presentation(&catalog, None).unwrap();
        assert_eq!(automatic.default, Some(ModelDefault::Automatic));
        assert_eq!(automatic.name, "Claude Haiku 4.5");
        assert_eq!(automatic.provider, "Anthropic");
        assert_eq!(automatic.key, "anthropic/claude-haiku-4-5");

        let chosen = model_presentation(&catalog, Some("claw/example-rewrite")).unwrap();
        assert_eq!(chosen.default, None);
    }

    /// With no ranked model listed, Claw's own default really answers.
    #[test]
    fn an_unset_model_without_a_ranked_catalog_is_claws_default() {
        let catalog = ModelCatalogState::Loaded(ModelCatalog {
            models: vec![example_choice(Vec::new())],
            default_key: Some("claw/example-rewrite".into()),
            default_name: Some("Example Rewrite".into()),
            default_variant: None,
        });

        let default = model_presentation(&catalog, None).unwrap();
        assert_eq!(default.default, Some(ModelDefault::Claw));
        assert_eq!(default.name, "Example Rewrite");
    }

    #[test]
    fn claw_failure_copy_preserves_the_actionable_error() {
        let state = ModelCatalogState::Failed(
            "Claw /api/model failed: config.providers was invalid".into(),
        );

        let copy = claw_unavailable_copy(&state, ClawFeature::Transformation).unwrap();

        assert_eq!(copy.title, "Claw is unavailable");
        assert_eq!(
            copy.description,
            "Hex could not load the Claw model catalog."
        );
        assert_eq!(
            copy.error.as_deref(),
            Some("Claw /api/model failed: config.providers was invalid")
        );
        assert!(copy.can_retry);
        assert!(!copy.can_open_setup);
    }

    #[test]
    fn claw_transformation_copy_describes_modes_without_changing_actions() {
        let loading =
            claw_unavailable_copy(&ModelCatalogState::Loading, ClawFeature::Transformation)
                .unwrap();
        assert_eq!(loading.title, "Checking for Claw");
        assert_eq!(
            loading.description,
            "Claw transformation will be available after Hex connects to Claw."
        );
        assert!(!loading.can_retry);
        assert!(!loading.can_open_setup);

        let missing = claw_unavailable_copy(
            &ModelCatalogState::NotRunning,
            ClawFeature::Transformation,
        )
        .unwrap();
        assert_eq!(missing.title, "Claw isn't running");
        assert_eq!(
            missing.description,
            "Install or start Claw to transform dictated text."
        );
        assert_eq!(missing.error, None);
        assert!(missing.can_retry);
        assert_eq!(missing.retry_label, "Check again");
        assert!(missing.can_open_setup);

        let failed = ModelCatalogState::Failed("catalog failure".into());
        let error = claw_unavailable_copy(&failed, ClawFeature::Transformation).unwrap();
        assert_eq!(error.title, "Claw is unavailable");
        assert_eq!(error.error.as_deref(), Some("catalog failure"));
        assert!(error.can_retry);
        assert!(!error.can_open_setup);
        let loaded = ModelCatalogState::Loaded(ModelCatalog {
            models: Vec::new(),
            default_key: None,
            default_name: None,
            default_variant: None,
        });
        assert!(claw_unavailable_copy(&loaded, ClawFeature::Transformation).is_none());
    }

    #[test]
    fn claw_errors_are_bounded_without_splitting_utf8() {
        let error = "é".repeat(MAX_CLAW_ERROR_BYTES);
        let bounded = bounded_claw_error(&error);

        assert!(bounded.ends_with('…'));
        assert!(bounded.is_char_boundary(bounded.len()));
        assert!(bounded.len() <= MAX_CLAW_ERROR_BYTES + '…'.len_utf8());
    }

    #[test]
    fn default_model_exposes_its_thinking_variants() {
        let catalog = ModelCatalog {
            models: vec![example_choice(vec!["low".into(), "high".into()])],
            default_key: Some("claw/example-rewrite".into()),
            default_name: Some("Example Rewrite".into()),
            default_variant: None,
        };

        assert_eq!(model_variants(&catalog, None), ["low", "high"]);
    }
}

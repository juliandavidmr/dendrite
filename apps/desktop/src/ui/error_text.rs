//! Errors from the domain crates in the interface language. Those crates keep English
//! `Display` texts (logs, tests); the UI shows these translations instead.

use std::error::Error;

use notes_ai::AiError;
use notes_eval::EvalError;
use notes_i18n::t;
use notes_runner::ExecutionError;
use notes_storage::StoreError;
use notes_sync::SyncError;

/// Translated text for any error the desktop shows; unknown errors keep their own text.
pub(crate) fn localize(error: &(dyn Error + 'static)) -> String {
    if let Some(error) = error.downcast_ref::<AiError>() {
        ai(error)
    } else if let Some(error) = error.downcast_ref::<EvalError>() {
        eval(error)
    } else if let Some(error) = error.downcast_ref::<ExecutionError>() {
        runner(error)
    } else if let Some(error) = error.downcast_ref::<StoreError>() {
        store(error)
    } else if let Some(error) = error.downcast_ref::<SyncError>() {
        sync(error)
    } else {
        error.to_string()
    }
}

pub(crate) fn ai(error: &AiError) -> String {
    match error {
        AiError::ProviderDisabled => t!("errors.ai.provider_disabled"),
        AiError::MissingApiKey => t!("errors.ai.missing_api_key"),
        AiError::InvalidEndpoint => t!("errors.ai.invalid_endpoint"),
        AiError::UnsupportedPlatform => t!("errors.ai.unsupported_platform"),
        AiError::TransportFailed => t!("errors.ai.transport_failed"),
        AiError::CliNotFound(cli) => t!("errors.ai.cli_not_found", cli = format!("{cli:?}")),
        AiError::CliFailed(message) => t!("errors.ai.cli_failed", message = message),
        AiError::InvalidResponse => t!("errors.ai.invalid_response"),
        AiError::InvalidSelection => t!("errors.ai.invalid_selection"),
        AiError::InvalidViewSpec => t!("errors.ai.invalid_view_spec"),
    }
}

pub(crate) fn eval(error: &EvalError) -> String {
    match error {
        EvalError::MissingVariable(name) => t!("errors.eval.missing_variable", name = name),
        EvalError::MissingControl(name) => t!("errors.eval.missing_control", name = name),
        EvalError::MissingNote(id) => t!("errors.eval.missing_note", id = id.0),
        EvalError::MissingNoteVariable(id, name) => {
            t!("errors.eval.missing_note_variable", name = name, id = id.0)
        }
        EvalError::MissingField(field) => t!("errors.eval.missing_field", field = field),
        EvalError::TypeMismatch(expected) => t!("errors.eval.type_mismatch", expected = expected),
        EvalError::DivisionByZero => t!("errors.eval.division_by_zero"),
        EvalError::NonFiniteNumber => t!("errors.eval.non_finite_number"),
        EvalError::EmptyAggregate => t!("errors.eval.empty_aggregate"),
        EvalError::DepthLimit => t!("errors.eval.depth_limit"),
    }
}

pub(crate) fn runner(error: &ExecutionError) -> String {
    match error {
        ExecutionError::ManualTriggerRequired => t!("errors.runner.manual_trigger_required"),
        ExecutionError::JavaScriptDisabled => t!("errors.runner.javascript_disabled"),
        ExecutionError::BashOptInRequired => t!("errors.runner.bash_opt_in_required"),
        ExecutionError::UnsupportedOnWeb => t!("errors.runner.unsupported_on_web"),
        ExecutionError::BashUnavailable => t!("errors.runner.bash_unavailable"),
        ExecutionError::StepLimitExceeded => t!("errors.runner.step_limit_exceeded"),
        ExecutionError::JavaScript(reason) => t!("errors.runner.javascript", reason = reason),
        ExecutionError::BashIo(reason) => t!("errors.runner.bash_io", reason = reason),
    }
}

pub(crate) fn store(error: &StoreError) -> String {
    match error {
        // Driver-level failures carry their own (English) diagnostics.
        StoreError::Sql(_) | StoreError::Json(_) | StoreError::Io(_) => error.to_string(),
        StoreError::StaleRevision => t!("errors.store.stale_revision"),
        StoreError::NoteNotFound(id) => t!("errors.store.note_not_found", id = id.0),
        StoreError::FolderNotFound(id) => t!("errors.store.folder_not_found", id = id.0),
        StoreError::MaxDepthExceeded { max } => t!("errors.store.max_depth_exceeded", max = max),
        StoreError::CycleDetected => t!("errors.store.cycle_detected"),
        StoreError::InvalidFolderName => t!("errors.store.invalid_folder_name"),
        StoreError::UnsupportedSchema(version) => {
            t!("errors.store.unsupported_schema", version = version)
        }
        StoreError::UnsupportedImage => t!("errors.store.unsupported_image"),
        StoreError::AssetTooLarge { max } => {
            t!("errors.store.asset_too_large", max = max / (1024 * 1024))
        }
    }
}

pub(crate) fn sync(error: &SyncError) -> String {
    match error {
        SyncError::AuthenticationFailed => t!("errors.sync.authentication_failed"),
        SyncError::ClockExhausted => t!("errors.sync.clock_exhausted"),
        SyncError::InvalidLocalTimestamp => t!("errors.sync.invalid_local_timestamp"),
        SyncError::ConflictingTimestamp(timestamp) => t!(
            "errors.sync.conflicting_timestamp",
            timestamp = format!("{timestamp:?}")
        ),
        SyncError::UnsupportedVersion(version) => {
            t!("errors.sync.unsupported_version", version = version)
        }
        SyncError::UnpinnedView => t!("errors.sync.unpinned_view"),
        SyncError::MessageTooLarge => t!("errors.sync.message_too_large"),
        SyncError::Codec => t!("errors.sync.codec"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// English output must stay identical to the crates' own `Display` texts.
    #[test]
    fn english_matches_domain_display_texts() {
        let boxed: Vec<Box<dyn Error>> = vec![
            Box::new(AiError::MissingApiKey),
            Box::new(AiError::CliFailed("boom".into())),
            Box::new(EvalError::DivisionByZero),
            Box::new(EvalError::MissingVariable("rent".into())),
            Box::new(ExecutionError::BashOptInRequired),
            Box::new(StoreError::CycleDetected),
            Box::new(StoreError::AssetTooLarge {
                max: 8 * 1024 * 1024,
            }),
            Box::new(SyncError::UnsupportedVersion(3)),
        ];
        for error in boxed {
            assert_eq!(localize(error.as_ref()), error.to_string());
        }
    }
}

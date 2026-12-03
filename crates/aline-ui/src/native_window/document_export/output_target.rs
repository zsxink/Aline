//! 导出目标授权：新建只能无覆盖发布，替换必须绑定用户确认前的文件观察。

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use aline_source::{
    AtomicFailure, AtomicFailureKind, Cancellation, DiskVersion, ExistingTarget, IoBudget,
    ReplacementCleanup, ReplacementDurability,
    fs::{FileIdentity, FsError, file_identity, verify_ordinary_directory},
};
use gpui::{Context, PromptButton, PromptLevel, Window};

use super::super::NativeDocumentWindow;
use super::html_publish::{HtmlPublishError, file_error, publish_new};
use crate::document::MAX_RESOURCE_BYTES;

pub(in crate::native_window) enum OutputTarget {
    New(PathBuf, FileIdentity),
    Replace(Box<ExistingTarget>, FileIdentity),
}

impl OutputTarget {
    pub(in crate::native_window) fn observe(
        target: PathBuf,
        source: &Path,
        extension: &str,
        cancellation: &Cancellation,
    ) -> Result<Self, HtmlPublishError> {
        if cancellation.is_cancelled() {
            return Err(HtmlPublishError::Cancelled);
        }
        let valid_extension = target
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case(extension));
        if !valid_extension || target == source {
            return Err(HtmlPublishError::TargetConflict);
        }
        let parent = target.parent().ok_or(HtmlPublishError::Io)?;
        let parent = verify_ordinary_directory(parent).map_err(file_error)?;
        match file_identity(&target) {
            Err(FsError::NotFound) => Ok(Self::New(target, parent)),
            Ok(identity) if file_identity(source).is_ok_and(|source| source == identity) => {
                Err(HtmlPublishError::TargetConflict)
            }
            Ok(_) => ExistingTarget::observe(
                &target,
                DiskVersion::from_value(0),
                IoBudget::new(MAX_RESOURCE_BYTES),
                cancellation,
            )
            .map(|target| Self::Replace(Box::new(target), parent))
            .map_err(|error| replacement_error(&error)),
            Err(error) => Err(file_error(error)),
        }
    }

    pub(super) fn path(&self) -> &Path {
        match self {
            Self::New(path, _) => path,
            Self::Replace(target, _) => target.path(),
        }
    }

    pub(super) fn check_directory(&self) -> Result<&Path, HtmlPublishError> {
        let expected = match self {
            Self::New(_, parent) | Self::Replace(_, parent) => parent,
        };
        let directory = self.path().parent().ok_or(HtmlPublishError::Io)?;
        if !verify_ordinary_directory(directory).is_ok_and(|identity| &identity == expected) {
            return Err(HtmlPublishError::TargetConflict);
        }
        Ok(directory)
    }

    pub(in crate::native_window) fn publish(
        &self,
        bytes: &[u8],
        cancellation: &Cancellation,
    ) -> Result<(), HtmlPublishError> {
        let parent = self.check_directory()?;
        let Self::Replace(expected, _) = self else {
            return publish_new(self.path(), bytes, cancellation);
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| HtmlPublishError::Io)?;
        let staging = parent.join(format!(
            ".aline-export-{}-{}.staging",
            std::process::id(),
            now.as_nanos()
        ));
        match expected.replace_bytes(
            bytes,
            &staging,
            IoBudget::new(MAX_RESOURCE_BYTES),
            cancellation,
        ) {
            Ok((ReplacementDurability::Synchronized, ReplacementCleanup::Removed)) => Ok(()),
            Ok(_) => Err(HtmlPublishError::PublicationUncertain),
            Err(error) => {
                let _ = error.discard_unpublished_replacement_staging();
                Err(replacement_error(&error))
            }
        }
    }
}

pub(in crate::native_window) fn confirm_replace(
    window: &mut Window,
    cx: &mut Context<NativeDocumentWindow>,
    translator: &aline_app_core::Translator,
    target: &OutputTarget,
) -> impl Future<Output = bool> + use<> {
    let new_target = matches!(target, OutputTarget::New(..));
    let response = if new_target {
        None
    } else if let (Ok(cancel), Ok(replace), Ok(message)) = (
        translator.t("export.cancel_overwrite"),
        translator.t("export.overwrite"),
        translator.t("export.confirm_overwrite"),
    ) {
        Some(window.prompt(
            PromptLevel::Warning,
            &message,
            target.path().file_name().and_then(|name| name.to_str()),
            &[PromptButton::cancel(cancel), PromptButton::new(replace)],
            cx,
        ))
    } else {
        None
    };
    async move {
        match response {
            Some(response) => response.await == Ok(1),
            None => new_target,
        }
    }
}

fn replacement_error(error: &AtomicFailure) -> HtmlPublishError {
    match error.kind() {
        AtomicFailureKind::Cancelled { .. } => HtmlPublishError::Cancelled,
        AtomicFailureKind::Budget { .. } => HtmlPublishError::Budget,
        AtomicFailureKind::Conflict { .. }
        | AtomicFailureKind::TargetDirectoryChanged
        | AtomicFailureKind::ExistingTarget { .. } => HtmlPublishError::TargetConflict,
        AtomicFailureKind::Io { source, .. } if source.kind() == ErrorKind::NotFound => {
            HtmlPublishError::TargetConflict
        }
        AtomicFailureKind::Io { source, .. } => HtmlPublishError::from_io(source.kind()),
        AtomicFailureKind::PublishedTargetUnverified { .. } => {
            HtmlPublishError::PublicationUncertain
        }
        _ => HtmlPublishError::Io,
    }
}

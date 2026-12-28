//! 原生窗口同源协调器的无窗口回归；真实 chooser/菜单/焦点另作 macOS 实验。

use std::error::Error;
use std::io::{self, Cursor};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};

use aline_buffer::SelectionSpec;

use crate::EditorMode;
use crate::{ReadonlyFileAccess, ReadonlyFileInput};

use super::recovery_panel::{
    RecoveryClaims, RecoveryPanelAction, RecoveryPanelEntryStatus, RecoveryPanelState,
    RecoveryPanelStep,
};
use super::recovery_runtime::production_recovery_with;
use crate::application::recovery_owner::{RecoveryClaimOutcome, RecoveryOwner, RecoveryScanSettle};
use crate::document::{
    ReadonlySession, RecoveredDocument, RecoveredPath, RecoveryDocumentId, RecoveryGenerationScan,
    RecoveryGenerationStatus, RecoveryLineageDisposition, RecoveryLineageScan, RecoveryScan,
    RestoredRecovery, SessionOwner, TabId, WindowId, WriteKind,
};
#[cfg(target_os = "macos")]
use crate::document::{
    RecoveredOpenError, RecoveryConfig, RecoveryDiscardCompletion, RecoveryGenerationInput,
    RecoveryPublishOutcome, RecoveryResourceInput, RecoveryRestoreCompletion, RecoveryRestoreError,
    RecoveryRoot, RecoveryStore, ResourceError, RetireOutcome, TempRoot, UnavailableResources,
};
#[cfg(target_os = "macos")]
use aline_source::Cancellation;
#[cfg(target_os = "macos")]
use std::sync::Arc;

struct Files<'a>(&'a [u8]);
impl<'a> ReadonlyFileAccess for Files<'a> {
    type Reader = Cursor<&'a [u8]>;
    fn open(&self, _: &Path) -> io::Result<ReadonlyFileInput<Self::Reader>> {
        Ok(ReadonlyFileInput::new(
            Cursor::new(self.0),
            self.0.len() as u64,
            true,
        ))
    }
}

#[test]
fn appearance_mode_maps_to_the_native_window_appearance() {
    use aline_app_core::AppearanceMode;
    use gpui::WindowAppearance;

    assert_eq!(
        super::platform_appearance(AppearanceMode::FollowSystem),
        None
    );
    assert_eq!(
        super::platform_appearance(AppearanceMode::Light),
        Some(WindowAppearance::Light)
    );
    assert_eq!(
        super::platform_appearance(AppearanceMode::Sepia),
        Some(WindowAppearance::Light)
    );
    assert_eq!(
        super::platform_appearance(AppearanceMode::Dark),
        Some(WindowAppearance::Dark)
    );
}

#[test]
fn follow_system_content_mode_resolves_only_light_and_dark() {
    use aline_app_core::AppearanceMode;
    use gpui::WindowAppearance;

    let follow = |native| super::effective_content_mode(AppearanceMode::FollowSystem, native);
    assert_eq!(follow(WindowAppearance::Light), AppearanceMode::Light);
    assert_eq!(
        follow(WindowAppearance::VibrantLight),
        AppearanceMode::Light
    );
    assert_eq!(follow(WindowAppearance::Dark), AppearanceMode::Dark);
    assert_eq!(follow(WindowAppearance::VibrantDark), AppearanceMode::Dark);
    // 显式模式不受系统明暗影响。
    assert_eq!(
        super::effective_content_mode(AppearanceMode::Sepia, WindowAppearance::Light),
        AppearanceMode::Sepia
    );
    assert_eq!(
        super::effective_content_mode(AppearanceMode::Light, WindowAppearance::Dark),
        AppearanceMode::Light
    );
}

#[test]
fn status_mode_toggle_switches_between_visual_and_source() {
    assert_eq!(super::toggled_mode(EditorMode::Visual), EditorMode::Source);
    assert_eq!(super::toggled_mode(EditorMode::Source), EditorMode::Visual);
}

#[test]
fn start_page_is_shown_only_when_no_document_tab_exists() {
    assert!(super::start_page_visible(0));
    assert!(!super::start_page_visible(1));
    assert!(!super::start_page_visible(3));
}

#[test]
fn untitled_document_start_is_editable_and_empty() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    assert_eq!(state.tab_count(), 1);
    assert!(
        state
            .session()
            .and_then(ReadonlySession::document)
            .is_none()
    );

    let request = state.request_open()?;
    let job = state
        .accept_untitled(&request)
        .ok_or("未命名文档应可发起")?;
    let (next, prepared) = state.read_finished(job.read_with(&Files(b"")), false, |_| Ok(()));
    assert!(next.is_none());
    assert!(prepared.is_some(), "未命名文档应成功打开");

    let document = state
        .session()
        .and_then(ReadonlySession::document)
        .ok_or("未命名文档应进入编辑器")?;
    assert_eq!(document.path(), Path::new(""));
    assert!(document.is_editable());
    assert_eq!(document.core().buffer_text()?, "");
    assert_eq!(document.core().mode(), EditorMode::Visual);
    let views = state.tab_views();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].name(), None, "未命名标签使用占位名");
    assert!(!views[0].modified());
    assert!(views[0].active());
    Ok(())
}

#[test]
fn dialog_cancel_and_failure_restore_focus_without_creating_a_document()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let request = state.request_open()?;
    assert!(state.accept_dialog(&request, Ok(None)).is_none());
    assert!(state.take_focus_return());
    assert!(!state.take_focus_return());
    assert!(state.feedback_key().is_none());
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_none()
    );
    let request = state.request_open()?;
    assert!(state.accept_dialog(&request, Err(())).is_none());
    assert_eq!(state.feedback_key(), Some("open_error.dialog"));
    assert!(state.take_focus_return());
    assert!(!state.session().is_some_and(ReadonlySession::is_loading));
    Ok(())
}

#[test]
fn chooser_extension_rejection_is_localized_and_never_starts_a_reader() -> Result<(), Box<dyn Error>>
{
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let request = state.request_open()?;
    assert!(
        state
            .accept_dialog(&request, Ok(Some(vec![PathBuf::from("a.txt")])))
            .is_none()
    );
    assert_eq!(state.feedback_key(), Some("open_error.extension"));
    assert!(state.take_focus_return());
    assert!(!state.session().is_some_and(ReadonlySession::is_loading));
    Ok(())
}

#[test]
fn one_running_read_and_one_latest_queued_read_keep_replacements_bounded()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let a = state.request_open()?;
    let running = state
        .accept_dialog(&a, Ok(Some(vec![PathBuf::from("a.md")])))
        .ok_or("missing A")?;
    let b = state.request_open()?;
    assert!(
        state
            .accept_dialog(&b, Ok(Some(vec![PathBuf::from("b.MD")])))
            .is_none()
    );
    let c = state.request_open()?;
    assert!(
        state
            .accept_dialog(&c, Ok(Some(vec![PathBuf::from("c.md")])))
            .is_none()
    );
    let (next, _) = state.read_finished(running.read_with(&Files(b"A")), false, |_| Ok(()));
    let latest = next.ok_or("missing latest queued read")?;
    let (next, _) = state.read_finished(latest.read_with(&Files(b"C")), false, |_| Ok(()));
    assert!(next.is_none());
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("missing C")?;
    assert_eq!(document.core().buffer_text()?, "C");
    assert_eq!(document.path(), Path::new("c.md"));
    assert!(!document.core().has_open_block());
    assert_eq!(document.core().history_node_count(), 0);
    Ok(())
}

#[test]
fn close_and_stale_dialog_never_restore_focus_or_revive_ready_state() -> Result<(), Box<dyn Error>>
{
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let old = state.request_open()?;
    let latest = state.request_open()?;
    assert!(state.accept_dialog(&old, Ok(None)).is_none());
    assert!(!state.take_focus_return());
    let job = state
        .accept_dialog(&latest, Ok(Some(vec![PathBuf::from("a.md")])))
        .ok_or("missing A")?;
    state.take_focus_return();
    state.close_window(false);
    let (next, _) = state.read_finished(job.read_with(&Files(b"A")), false, |_| Ok(()));
    assert!(next.is_none());
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_none()
    );
    assert!(!state.take_focus_return());
    assert!(state.request_open().is_err());
    Ok(())
}

#[test]
fn production_window_entry_remains_compiled() -> Result<(), Box<dyn Error>> {
    let _ = super::open_initial_window;
    for locale in [aline_app_core::Locale::ZhCn, aline_app_core::Locale::En] {
        let translator = aline_app_core::Translator::embedded(locale)?;
        assert!(super::NativeWindowCopy::new(translator).is_ok());
    }
    Ok(())
}

#[test]
fn document_command_feedback_keys_are_renderable() -> Result<(), Box<dyn Error>> {
    // 空窗与图片标签上的菜单命令只经 feedback 键给出说明；键必须同时存在于
    // 状态栏文案表，否则拒绝被静默丢弃，等于没有说明。
    for locale in [aline_app_core::Locale::ZhCn, aline_app_core::Locale::En] {
        let translator = aline_app_core::Translator::embedded(locale)?;
        let copy = super::NativeWindowCopy::new(translator)?;
        for key in ["find.no_document", "export.no_document"] {
            assert!(
                copy.errors.contains_key(key),
                "反馈键 {key} 不在状态栏文案表里"
            );
        }
    }
    Ok(())
}

#[test]
fn open_input_rejections_have_renderable_feedback_keys() -> Result<(), Box<dyn Error>> {
    use std::io;

    use crate::OpenInputError;

    let errors = [
        OpenInputError::EmptyPath,
        OpenInputError::InvalidPath,
        OpenInputError::InvalidCwd,
        OpenInputError::UnsupportedUrl,
        OpenInputError::RemoteHost,
        OpenInputError::InvalidUrl,
        OpenInputError::InvalidUtf8Url,
        OpenInputError::Missing,
        OpenInputError::NotAFile,
        OpenInputError::PermissionDenied,
        OpenInputError::Io(io::ErrorKind::Other),
    ];
    for locale in [aline_app_core::Locale::ZhCn, aline_app_core::Locale::En] {
        let translator = aline_app_core::Translator::embedded(locale)?;
        let copy = super::NativeWindowCopy::new(translator)?;
        for error in errors {
            let key = super::open_input_error_key(error);
            assert!(
                copy.errors.contains_key(key),
                "打开输入拒绝 {error:?} 的反馈键 {key} 不在状态栏文案表里"
            );
        }
    }
    Ok(())
}

#[test]
fn close_prompt_copy_interpolates_the_file_name() -> Result<(), Box<dyn Error>> {
    for locale in [aline_app_core::Locale::ZhCn, aline_app_core::Locale::En] {
        let translator = aline_app_core::Translator::embedded(locale)?;
        let copy = super::NativeWindowCopy::new(translator)?;
        let title = copy.close_prompt_title("notes.md")?;
        assert!(title.contains("notes.md"), "标题应带文件名：{title}");
        for label in [
            &copy.close_prompt_save,
            &copy.close_prompt_discard,
            &copy.close_prompt_cancel,
            &copy.close_prompt_hint,
            &copy.close_prompt_untitled,
        ] {
            assert!(!label.is_empty(), "关闭询问文案不得为空");
        }
    }
    Ok(())
}

#[test]
fn newly_opened_large_document_defaults_source_with_specific_reason() -> Result<(), Box<dyn Error>>
{
    let bytes = "中".repeat((4 * 1024 * 1024) / 3 + 1).into_bytes();
    assert!(bytes.len() > 4 * 1024 * 1024);
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("large.md")])))
        .ok_or("job")?;
    state.read_finished(job.read_with(&Files(&bytes)), false, |_| Ok(()));
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("document")?;
    assert_eq!(document.core().mode(), EditorMode::Source);
    assert_eq!(state.feedback_key(), Some("reading.large_source"));
    assert_eq!(super::parse_fallback_key(document.parsed()), None);
    assert_eq!(document.core().history_node_count(), 0);
    assert!(!document.core().has_open_block());
    Ok(())
}

#[test]
fn configured_large_document_threshold_changes_initial_view_with_same_reason()
-> Result<(), Box<dyn Error>> {
    let bytes = "中".repeat(1024).into_bytes();
    assert!(bytes.len() > 1024);
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    state.set_large_document_source_threshold(1024);
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("threshold.md")])))
        .ok_or("job")?;
    state.read_finished(job.read_with(&Files(&bytes)), false, |_| Ok(()));
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("document")?;
    assert_eq!(document.core().mode(), EditorMode::Source);
    assert_eq!(state.feedback_key(), Some("reading.large_source"));
    drop(state);

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    state.set_large_document_source_threshold(1024 * 1024);
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("threshold.md")])))
        .ok_or("job")?;
    state.read_finished(job.read_with(&Files(&bytes)), false, |_| Ok(()));
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("document")?;
    assert_eq!(document.core().mode(), EditorMode::Visual);
    assert_eq!(state.feedback_key(), None);
    Ok(())
}

#[test]
fn layout_failures_distinguish_budget_from_internal_errors() {
    use super::layout_error_key;
    use super::readonly_layout::LayoutError;
    for error in [
        LayoutError::Budget,
        LayoutError::ItemBytes {
            needed: 2,
            limit: 1,
        },
        LayoutError::ItemNodes {
            needed: 2,
            limit: 1,
        },
        LayoutError::TableColumns {
            needed: 2,
            limit: 1,
        },
    ] {
        assert_eq!(layout_error_key(error), "open_error.budget");
    }
    for error in [
        LayoutError::InvalidEnvironment,
        LayoutError::InvalidRange,
        LayoutError::StaleInput,
        LayoutError::GenerationExhausted,
    ] {
        assert_eq!(layout_error_key(error), "open_error.internal");
    }
}

fn limits_with_parse_budget(parse: aline_markdown::ParseBudget) -> crate::ReadonlyOpenLimits {
    crate::ReadonlyOpenLimits::new(
        aline_source::StorageBudget::new(super::MAX_DOCUMENT_BYTES),
        crate::DocLimits::new(
            aline_buffer::TextBudget::new(super::MAX_DOCUMENT_BYTES),
            aline_buffer::LineIndexBudget::new(1_000_000),
            aline_buffer::HistoryBudget::new(0, 0),
        ),
        aline_markdown::ParseConfig::m0(),
        parse,
    )
}

#[test]
fn failed_reader_preparation_keeps_the_published_document_and_mode() -> Result<(), Box<dyn Error>> {
    use super::readonly_layout::LayoutError;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let first = state.request_open()?;
    let job = state
        .accept_dialog(&first, Ok(Some(vec![PathBuf::from("a.md")])))
        .ok_or("job A")?;
    let (next, prepared) = state.read_finished(job.read_with(&Files(b"a\n\nb")), false, |_| Ok(()));
    assert!(next.is_none());
    assert_eq!(prepared, Some(()));
    let stable_id = state
        .session()
        .and_then(|session| session.document())
        .ok_or("A")?
        .core()
        .document_id()
        .clone();
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("A")?
        .switch_mode(EditorMode::Source)?;

    let second = state.request_open()?;
    let job = state
        .accept_dialog(&second, Ok(Some(vec![PathBuf::from("b.md")])))
        .ok_or("job B")?;
    let (next, prepared) = state.read_finished(job.read_with(&Files(b"c\nd")), false, |_| {
        Err::<(), LayoutError>(LayoutError::Budget)
    });
    assert!(next.is_none());
    assert!(prepared.is_none());
    assert_eq!(state.feedback_key(), Some("open_error.budget"));
    assert!(!state.session().is_some_and(ReadonlySession::is_loading));
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("A")?;
    assert_eq!(document.core().document_id(), &stable_id);
    assert_eq!(document.path(), Path::new("a.md"));
    assert_eq!(document.core().mode(), EditorMode::Source);
    assert_eq!(document.core().buffer_text()?, "a\n\nb");
    Ok(())
}

#[test]
fn first_open_preparation_failure_reports_without_publishing_a_document()
-> Result<(), Box<dyn Error>> {
    use super::readonly_layout::LayoutError;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("a.md")])))
        .ok_or("job")?;
    let (next, prepared) = state.read_finished(job.read_with(&Files(b"# t")), false, |_| {
        Err::<(), LayoutError>(LayoutError::ItemBytes {
            needed: 2,
            limit: 1,
        })
    });
    assert!(next.is_none());
    assert!(prepared.is_none());
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_none()
    );
    assert!(!state.session().is_some_and(ReadonlySession::is_loading));
    assert_eq!(state.feedback_key(), Some("open_error.budget"));
    Ok(())
}

#[test]
fn stale_completion_never_runs_reader_preparation() -> Result<(), Box<dyn Error>> {
    use super::readonly_layout::LayoutError;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let first = state.request_open()?;
    let job = state
        .accept_dialog(&first, Ok(Some(vec![PathBuf::from("a.md")])))
        .ok_or("job")?;
    let _ = state.request_open()?;
    let mut prepared = false;
    let (next, result) = state.read_finished(job.read_with(&Files(b"a")), false, |_| {
        prepared = true;
        Ok::<(), LayoutError>(())
    });
    assert!(!prepared);
    assert!(next.is_none());
    assert!(result.is_none());
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_none()
    );
    Ok(())
}

#[test]
fn parse_budget_fallback_opens_source_with_a_localized_reason() -> Result<(), Box<dyn Error>> {
    let limits = limits_with_parse_budget(aline_markdown::ParseBudget::m0().with_max_nodes(1));
    let mut state = super::NativeOpenCoordinator::for_test(limits);
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("fallback.md")])))
        .ok_or("job")?;
    let (next, prepared) =
        state.read_finished(job.read_with(&Files(b"# heading\n\nbody\n")), false, |_| {
            Ok(())
        });
    assert!(next.is_none());
    assert_eq!(prepared, Some(()));
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("document")?;
    assert_eq!(document.core().mode(), EditorMode::Source);
    assert_eq!(
        super::parse_fallback_key(document.parsed()),
        Some("reading.parse_budget_fallback")
    );
    assert_eq!(document.core().buffer_text()?, "# heading\n\nbody\n");
    assert!(!document.core().has_open_block());
    Ok(())
}

#[test]
fn parse_fallback_messages_cover_both_diagnostic_kinds() {
    use aline_markdown::DiagnosticKind;

    assert_eq!(
        super::parse_fallback_message(DiagnosticKind::BudgetExceeded),
        "reading.parse_budget_fallback"
    );
    assert_eq!(
        super::parse_fallback_message(DiagnosticKind::RawFallback),
        "reading.parse_raw_fallback"
    );
}

fn find_fixture(text: &[u8], editable: bool) -> Result<crate::ReadonlySession, Box<dyn Error>> {
    use crate::{DocLimits, ReadonlyOpenLimits, ReadonlySession};
    use aline_buffer::{HistoryBudget, LineIndexBudget, TextBudget};
    use aline_markdown::{ParseBudget, ParseConfig};
    use aline_source::StorageBudget;

    let bytes = 64 * 1024;
    let limits = ReadonlyOpenLimits::new(
        StorageBudget::new(bytes),
        DocLimits::new(
            TextBudget::new(bytes),
            LineIndexBudget::new(1024),
            HistoryBudget::new(32, bytes),
        ),
        ParseConfig::m0(),
        ParseBudget::m0(),
    );
    let mut session = ReadonlySession::new(if editable {
        limits.with_editing()
    } else {
        limits
    });
    let request = session.request_open()?;
    let read = session
        .accept_selection(&request, Some(vec![PathBuf::from("find.md")]))?
        .ok_or("open job")?;
    assert!(matches!(
        session.accept_open(read.read_with(&Files(text))),
        crate::OpenDisposition::Applied
    ));
    Ok(session)
}

#[test]
fn find_query_generation_and_working_version_reject_late_results() -> Result<(), Box<dyn Error>> {
    use super::find_panel::{FindDirection, SearchState};
    use aline_edit::{EditRefusal, FindCase};
    use gpui::SharedString;

    let mut session = find_fixture(b"Demo demo", true)?;
    let doc = session.document_mut().ok_or("document")?;
    let snapshot = doc.current_snapshot()?;
    let mut search = SearchState::default();
    let query = SharedString::from("demo");
    let old = search
        .submit(Some(snapshot.clone()), query.clone(), FindCase::Insensitive)
        .ok_or("old")?;
    search.query_changed(false);
    let (key, results) = search
        .submit(Some(snapshot.clone()), query.clone(), FindCase::Sensitive)
        .ok_or("new")?
        .run();
    assert!(search.complete(&key, results));
    let (old_key, old_results) = old.run();
    assert!(!search.complete(&old_key, old_results));
    let hit = search.target(
        &snapshot,
        query.clone(),
        FindCase::Sensitive,
        FindDirection::Next,
    )?;
    assert_eq!(hit.range().byte_range(), 5..9);
    assert!(search.accept_target(&hit));

    let identity = doc.input_identity()?;
    doc.edit_core()?.replace_selection(&identity, "!", 1)?;
    let changed = doc.current_snapshot()?;
    assert_ne!(changed.version(), snapshot.version());
    assert!(matches!(
        search.target(
            &changed,
            query.clone(),
            FindCase::Sensitive,
            FindDirection::Next
        ),
        Err(EditRefusal::StaleFindResults)
    ));
    let latest = search
        .submit(Some(changed), query, FindCase::Sensitive)
        .ok_or("latest")?;
    assert!(!search.accept_target(&hit));
    let (key, results) = latest.run();
    assert!(search.complete(&key, results));
    Ok(())
}

#[test]
fn find_same_matches_across_modes_and_replacement_field_change() -> Result<(), Box<dyn Error>> {
    use super::find_panel::{FindDirection, SearchState};
    use aline_edit::FindCase;
    use gpui::SharedString;

    let mut session = find_fixture(b"cat cat", false)?;
    let doc = session.document_mut().ok_or("document")?;
    let snapshot = doc.current_snapshot()?;
    let query = SharedString::from("cat");
    let case = FindCase::Sensitive;
    let mut search = SearchState::default();
    let (key, results) = search
        .submit(Some(snapshot.clone()), query.clone(), case)
        .ok_or("search")?
        .run();
    assert!(search.complete(&key, results));
    let last = search.target(&snapshot, query.clone(), case, FindDirection::Previous)?;
    assert_eq!(last.range().byte_range(), 4..7);
    assert!(search.accept_target(&last));
    doc.switch_mode(EditorMode::Source)?;
    let source = doc.current_snapshot()?;
    assert!(
        search
            .submit(Some(source.clone()), query.clone(), case)
            .is_none()
    );

    search.query_changed(true);
    assert!(!search.accept_target(&last));
    let (key, results) = search
        .submit(Some(source.clone()), query.clone(), case)
        .ok_or("replacement refresh")?
        .run();
    assert!(search.complete(&key, results));
    let next = search.target(&source, query, case, FindDirection::Next)?;
    assert_eq!(next.range().byte_range(), 0..3);
    Ok(())
}

#[test]
fn find_hidden_protected_and_visible_targets_choose_correct_reveal_mode()
-> Result<(), Box<dyn Error>> {
    use super::find_panel::reveal_in_source;

    let text = "中 [label](target)\n\n<!-- marker -->\n\nx &amp; y";
    let session = find_fixture(text.as_bytes(), false)?;
    let parsed = session.document().ok_or("document")?.parsed();
    for (query, source_expected) in [
        ("中", false),
        ("label", false),
        ("target", true),
        ("marker", true),
        ("amp", true),
        ("&amp;", false),
    ] {
        let start = text.find(query).ok_or("fixture range")?;
        let range = parsed.snapshot().src_range(start..start + query.len())?;
        assert_eq!(reveal_in_source(parsed, &range), source_expected, "{query}");
    }
    Ok(())
}

#[test]
fn md11_find_targets_reveal_in_source_and_reject_visual_replacement() -> Result<(), Box<dyn Error>>
{
    use super::find_panel::{replace_all_for_test, reveal_in_source};

    let raw = "---\ntitle: protected\n---\n\n[toc]\n\n字[^n]\n\n[^n]: definition";
    let mut session = find_fixture(raw.as_bytes(), true)?;
    let document = session.document_mut().ok_or("应存在文档")?;
    for query in ["protected", "[toc]", "definition"] {
        let start = raw.find(query).ok_or("应有灰区命中")?;
        let range = document
            .parsed()
            .snapshot()
            .src_range(start..start + query.len())?;
        assert!(reveal_in_source(document.parsed(), &range), "{query}");
        let identity = document.input_identity()?;
        let before = document.core().current_selection();
        assert!(matches!(
            replace_all_for_test(document, query.into(), "替换".into(), 0),
            Err(crate::DocError::Edit(
                aline_edit::EditRefusal::ProtectedRange { .. }
            ))
        ));
        assert_eq!(document.input_identity()?, identity);
        assert_eq!(document.core().current_selection(), before);
        assert_eq!(document.core().history_node_count(), 0);
        assert_eq!(document.core().buffer_text()?, raw);
    }
    Ok(())
}

#[test]
fn find_replace_all_rejects_stale_query_and_keeps_one_undo_step() -> Result<(), Box<dyn Error>> {
    use super::find_panel::replace_all_for_test;
    use crate::{CommitOutcome, DocError};
    use aline_edit::EditRefusal;

    let mut session = find_fixture(b"cat\n\ncat", true)?;
    let doc = session.document_mut().ok_or("document")?;
    let initial = doc.input_identity()?;
    let before = doc.core().current_selection();
    assert!(matches!(
        replace_all_for_test(doc, "cat".into(), "dog".into(), 1),
        Err(DocError::Edit(EditRefusal::StaleFindResults))
    ));
    assert_eq!(doc.input_identity()?, initial);
    assert_eq!(doc.core().current_selection(), before);
    assert_eq!(doc.core().undo_depth(), 0);
    assert_eq!(doc.core().buffer_text()?, "cat\n\ncat");
    assert!(matches!(
        replace_all_for_test(doc, "cat".into(), "dog".into(), 0)?,
        CommitOutcome::Committed { .. }
    ));
    assert_eq!(doc.core().buffer_text()?, "dog\n\ndog");
    assert_eq!(doc.core().undo_depth(), 1);
    doc.edit_core()?.undo()?;
    assert_eq!(doc.core().buffer_text()?, "cat\n\ncat");
    Ok(())
}

#[test]
fn find_panel_catalogs_cover_controls_status_and_count() -> Result<(), Box<dyn Error>> {
    for locale in [aline_app_core::Locale::ZhCn, aline_app_core::Locale::En] {
        let translator = aline_app_core::Translator::embedded(locale)?;
        for key in [
            "action.find",
            "find.query",
            "find.replacement",
            "find.previous",
            "find.next",
            "find.case_sensitive",
            "find.replace_current",
            "find.replace_all",
            "find.close",
            "find.empty",
            "find.no_matches",
            "find.no_document",
            "find.readonly",
            "find.pending",
            "find.failed",
            "find.refused",
        ] {
            assert!(!translator.t(key)?.is_empty());
        }
        let count = translator.t_with("find.count", &[("current", "2"), ("total", "3")])?;
        assert!(count.contains('2') && count.contains('3'));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn advanced_preferences_show_markdown_association_guidance() -> Result<(), Box<dyn Error>> {
    let keys = super::preferences::advanced_guidance_keys();
    assert_eq!(
        keys,
        &[
            "settings.markdown_association",
            "settings.markdown_association_hint"
        ],
        "macOS 高级分区应只显示 Markdown 关联标题与指引"
    );
    for locale in [aline_app_core::Locale::ZhCn, aline_app_core::Locale::En] {
        let translator = aline_app_core::Translator::embedded(locale)?;
        for key in keys {
            assert!(
                !translator.t(key)?.trim().is_empty(),
                "{locale:?} 缺少 {key}"
            );
        }
        let hint = translator.t("settings.markdown_association_hint")?;
        let route: &[&str] = match locale {
            aline_app_core::Locale::ZhCn => &["显示简介", "打开方式", "全部更改"],
            aline_app_core::Locale::En => &["Get Info", "Open With", "Change All"],
        };
        for part in route {
            assert!(
                hint.contains(part),
                "{locale:?} 指引必须说明系统选择路径中的「{part}」"
            );
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
#[test]
fn advanced_preferences_keep_placeholder_without_macos_guidance() {
    assert!(
        super::preferences::advanced_guidance_keys().is_empty(),
        "非 macOS 平台没有系统关联指引，应保留「无高级设置」占位"
    );
}

/// 本文件内的临时保存目录；不跨模块导出，Drop 时递归清理。
#[cfg(target_os = "macos")]
struct WindowSaveDir(PathBuf);

#[cfg(target_os = "macos")]
impl WindowSaveDir {
    /// 在系统临时目录下独占创建本测试使用的目录。
    fn create(prefix: &str) -> Result<Self, Box<dyn Error>> {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        for attempt in 0..100u32 {
            let candidate = std::env::temp_dir().join(format!(
                "{prefix}-{}-{nonce:x}-{attempt}",
                std::process::id()
            ));
            match std::fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self(candidate)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err("无法创建保存测试目录".into())
    }
}

#[cfg(target_os = "macos")]
impl Drop for WindowSaveDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 用 `Files` 适配器按给定字节打开绝对路径上的可编辑文档。
#[cfg(target_os = "macos")]
fn open_window_document(
    state: &mut super::NativeOpenCoordinator,
    path: &Path,
    bytes: &[u8],
) -> Result<(), Box<dyn Error>> {
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![path.to_path_buf()])))
        .ok_or("应生成打开工作")?;
    let (next, prepared) = state.read_finished(job.read_with(&Files(bytes)), false, |_| Ok(()));
    assert!(next.is_none());
    assert_eq!(prepared, Some(()));
    // 打开成功本身会请求回焦；先消费，保存用例只验证保存处理器不新增。
    assert!(state.take_focus_return(), "打开成功应请求回焦");
    Ok(())
}

/// 后台标签及设置发布后新建的标签都使用同一个生效图片目录。
#[cfg(target_os = "macos")]
#[test]
fn image_directory_publication_updates_background_and_new_tabs() -> Result<(), Box<dyn Error>> {
    let directory = WindowSaveDir::create("aline-window-image-settings")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let mut owners = Vec::new();
    for name in ["a", "b", "c"] {
        if name == "c" {
            state.publish_image_settings(
                super::preferences::image_settings("media").ok_or("图片目录必须有效")?,
            );
        }
        if name != "a" {
            state.open_tab().ok_or("应创建空标签")?;
        }
        let parent = directory.0.join(name);
        std::fs::create_dir(&parent)?;
        let path = parent.join("notes.md");
        std::fs::write(&path, b"x\n")?;
        open_window_document(&mut state, &path, b"x\n")?;
        owners.push((state.owner(), parent));
    }

    let png = include_bytes!("../../../../scripts/fixtures/m4-v03/samples/plain.png");
    for (owner, parent) in owners {
        assert!(state.activate_tab(owner.tab()));
        let document = state
            .session_mut()
            .and_then(|session| session.document_mut())
            .ok_or("应切到对应 Markdown 文档")?;
        document
            .insert_image("pasted.png", png, 64 * 1024, 1)
            .map_err(|error| format!("{error:?}"))?;
        assert_eq!(std::fs::read(parent.join("media/pasted.png"))?, png);
        assert!(!parent.join("assets").exists());
    }
    Ok(())
}

/// 在全文范围打开旧式输入块；无窗口可编辑打开不会自动打开块。
#[cfg(target_os = "macos")]
fn open_window_block(
    state: &mut super::NativeOpenCoordinator,
    selection: SelectionSpec,
) -> Result<(), Box<dyn Error>> {
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?;
    let len = document.baseline().source().len();
    document.edit_core()?.open_block(0..len, selection)?;
    Ok(())
}

/// 在打开块的逻辑偏移处输入普通文本。
#[cfg(target_os = "macos")]
fn window_type(
    state: &mut super::NativeOpenCoordinator,
    at: usize,
    text: &str,
) -> Result<(), Box<dyn Error>> {
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .type_text(at, text, 0)?;
    Ok(())
}

/// 保存前后须逐项保持一致的文档可见状态。
#[cfg(target_os = "macos")]
#[derive(Debug, Eq, PartialEq)]
struct WindowSaveView {
    text: String,
    selection: SelectionSpec,
    version: crate::WorkingVersion,
    undo_depth: usize,
    history_nodes: usize,
}

#[cfg(target_os = "macos")]
fn window_save_view(
    state: &mut super::NativeOpenCoordinator,
) -> Result<WindowSaveView, Box<dyn Error>> {
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?;
    let snapshot = document.current_snapshot()?;
    Ok(WindowSaveView {
        text: snapshot.full_text(aline_buffer::TextBudget::new(super::MAX_DOCUMENT_BYTES))?,
        selection: document.core().current_selection(),
        version: snapshot.version(),
        undo_depth: document.core().undo_depth(),
        history_nodes: document.core().history_node_count(),
    })
}

#[cfg(target_os = "macos")]
#[test]
fn window_save_publishes_and_reports_saved() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-save")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;

    let before = window_save_view(&mut state)?;
    let job = state.request_save().ok_or("首次保存应返回后台工作")?;
    assert_eq!(state.feedback_key(), None);
    let completion = job.run();
    assert_eq!(
        state.settle_save(state.owner(), completion).feedback,
        Some("document.save_saved")
    );
    assert_eq!(fs::read(&target)?, b"xa\n");
    let entries = fs::read_dir(&directory.0)?.collect::<Result<Vec<_>, io::Error>>()?;
    assert_eq!(entries.len(), 1, "成功保存后目录不应残留 staging");
    assert_eq!(entries[0].file_name(), "notes.md");
    assert_eq!(
        window_save_view(&mut state)?,
        before,
        "保存不得改变文档可见状态"
    );
    assert!(!state.take_focus_return(), "保存不得设置回焦标记");
    assert_eq!(
        state
            .session_mut()
            .ok_or("missing session")?
            .close_document(),
        crate::CloseDisposition::Closed
    );

    // 成功保存后重新打开同一路径，继续输入并再次保存。
    open_window_document(&mut state, &target, b"xa\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 2, "b")?;
    let job = state.request_save().ok_or("成功保存后队列应可复用")?;
    let completion = job.run();
    assert_eq!(
        state.settle_save(state.owner(), completion).feedback,
        Some("document.save_saved")
    );
    assert_eq!(fs::read(&target)?, b"xab\n");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_html_raw_edit_saves_and_reopens_exact_disk_bytes() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let original = "\u{feff}<div>甲 &amp; <!--保留-->乙</div>\r\n\r\n尾";
    let expected = "\u{feff}<div>甲 &amp; <!--保留-->丙</div>\r\n\r\n尾";
    let directory = WindowSaveDir::create("aline-html-roundtrip")?;
    let target = directory.0.join("html.md");
    fs::write(&target, original.as_bytes())?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, &fs::read(&target)?)?;
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?;
    let snapshot = document.current_snapshot()?;
    let start = document
        .baseline()
        .source()
        .find('乙')
        .ok_or("应有替换位置")?;
    let selection = aline_buffer::SrcSelection::new(
        snapshot.text().src_offset(start)?,
        snapshot.text().src_offset(start + '乙'.len_utf8())?,
    )?;
    let identity = document.input_identity()?;
    assert!(document.open_visual_at(&identity, &selection)?);
    let identity = document.input_identity()?;
    document.edit_core()?.type_selection(&identity, "丙", 1)?;
    let save = state.request_save().ok_or("应生成保存操作")?;
    assert_eq!(
        state.settle_save(state.owner(), save.run()).feedback,
        Some("document.save_saved")
    );
    let bytes = fs::read(&target)?;
    assert_eq!(bytes, expected.as_bytes());
    assert_eq!(
        state
            .session_mut()
            .ok_or("missing session")?
            .close_document(),
        crate::CloseDisposition::Closed
    );

    open_window_document(&mut state, &target, &bytes)?;
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("应存在重开的文档")?;
    let drawn = document.parsed().projection().drawn_text();
    assert!(drawn.contains("甲 & 丙"));
    assert!(!drawn.contains("保留"));
    assert_eq!(document.core().history_node_count(), 0);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_save_while_composing_waits_and_cancel_preserves_input() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-waiting")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 1))?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .composition_start("候", 0)?;

    let before = window_save_view(&mut state)?;
    assert!(state.request_save().is_none(), "组合期保存应转入等待");
    assert!(state.save_waiting());
    assert_eq!(state.feedback_key(), Some("document.save_waiting"));

    assert!(state.cancel_save_wait());
    assert!(!state.save_waiting());
    assert_eq!(state.feedback_key(), Some("document.save_cancelled"));

    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?;
    assert!(
        document.core().composition().is_some(),
        "取消等待不得结束组合"
    );
    assert_eq!(
        document.core().wait().map(|wait| wait.status()),
        Some(crate::WaitStatus::Cancelled)
    );
    assert_eq!(
        window_save_view(&mut state)?,
        before,
        "取消等待不得改变输入状态"
    );
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .composition_cancel(2)?;
    assert!(!state.take_focus_return(), "等待与取消不得设置回焦标记");
    assert_eq!(fs::read(&target)?, b"x\n", "取消等待不得写盘");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_natural_platform_finish_saves_latest_snapshot() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let cases: [(crate::PublicationOutcome, &[u8]); 2] = [
        (
            crate::PublicationOutcome::PlatformConfirmed,
            "候y\n".as_bytes(),
        ),
        (crate::PublicationOutcome::PlatformCancelled, b"x\n"),
    ];
    for (outcome, expected) in cases {
        let directory = WindowSaveDir::create("aline-window-natural")?;
        let target = directory.0.join("notes.md");
        fs::write(&target, b"x\n")?;
        let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
        open_window_document(&mut state, &target, b"x\n")?;
        // 组合插入使用当前选区；选中首个字符后确认才能得到 `候y\n`。
        open_window_block(&mut state, SelectionSpec::new(0, 1))?;
        {
            let core = state
                .session_mut()
                .and_then(|session| session.document_mut())
                .ok_or("应存在可编辑文档")?
                .edit_core()?;
            core.composition_start("候", 0)?;
            core.composition_update("候y", 1)?;
        }
        assert!(state.request_save().is_none(), "组合期保存应转入等待");
        assert!(state.save_waiting());
        {
            let core = state
                .session_mut()
                .and_then(|session| session.document_mut())
                .ok_or("应存在可编辑文档")?
                .edit_core()?;
            match outcome {
                crate::PublicationOutcome::PlatformConfirmed => {
                    core.composition_commit(2)?;
                }
                crate::PublicationOutcome::PlatformCancelled => {
                    core.composition_cancel(2)?;
                }
            }
        }
        let Some(super::SaveIntent::Save(job)) = state.finish_save_wait_intent(outcome, 3) else {
            return Err("平台自然结束应继续保存".into());
        };
        let completion = job.run();
        assert_eq!(
            state.settle_save(state.owner(), completion).feedback,
            Some("document.save_saved")
        );
        assert_eq!(fs::read(&target)?, expected);
        assert!(
            state.finish_save_wait_intent(outcome, 4).is_none(),
            "等待句柄不得复用"
        );
    }
    Ok(())
}

/// 生产接线 `settle_after_input` 经 `finish_save_wait_intent` 结算等待；
/// 这里固定该入口在组合自然结束后继续保存最新快照。
#[cfg(target_os = "macos")]
#[test]
fn window_composition_end_intent_settles_wait_and_saves_latest_snapshot()
-> Result<(), Box<dyn Error>> {
    use std::fs;

    let cases: [(crate::PublicationOutcome, &[u8]); 2] = [
        (
            crate::PublicationOutcome::PlatformConfirmed,
            "候y\n".as_bytes(),
        ),
        (crate::PublicationOutcome::PlatformCancelled, b"x\n"),
    ];
    for (outcome, expected) in cases {
        let directory = WindowSaveDir::create("aline-window-intent")?;
        let target = directory.0.join("notes.md");
        fs::write(&target, b"x\n")?;
        let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
        open_window_document(&mut state, &target, b"x\n")?;
        // 组合插入使用当前选区；选中首个字符后确认才能得到 `候y\n`。
        open_window_block(&mut state, SelectionSpec::new(0, 1))?;
        {
            let core = state
                .session_mut()
                .and_then(|session| session.document_mut())
                .ok_or("应存在可编辑文档")?
                .edit_core()?;
            core.composition_start("候", 0)?;
            core.composition_update("候y", 1)?;
        }
        assert!(state.request_save().is_none(), "组合期保存应转入等待");
        assert!(state.save_waiting());
        {
            let core = state
                .session_mut()
                .and_then(|session| session.document_mut())
                .ok_or("应存在可编辑文档")?
                .edit_core()?;
            match outcome {
                crate::PublicationOutcome::PlatformConfirmed => {
                    core.composition_commit(2)?;
                }
                crate::PublicationOutcome::PlatformCancelled => {
                    core.composition_cancel(2)?;
                }
            }
        }
        let Some(super::SaveIntent::Save(job)) = state.finish_save_wait_intent(outcome, 3) else {
            return Err("组合自然结束后等待必须继续为保存意图".into());
        };
        assert!(!state.save_waiting(), "结算后等待必须退出");
        assert_eq!(state.feedback_key(), None, "进入写盘应清除等待反馈");
        let completion = job.run();
        assert_eq!(
            state.settle_save(state.owner(), completion).feedback,
            Some("document.save_saved")
        );
        assert_eq!(fs::read(&target)?, expected);
        assert!(
            state.finish_save_wait_intent(outcome, 4).is_none(),
            "等待句柄不得复用"
        );
    }
    Ok(())
}

/// 组合仍活动时生产由 `settle_after_input` 的 `composition_end` 守卫；
/// 直接调用协调器入口必须固定为拒绝路径，不得把等待误当成功或写盘。
#[cfg(target_os = "macos")]
#[test]
fn window_finish_save_wait_intent_while_composing_is_rejected_not_saved()
-> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-composing-reject")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 1))?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .composition_start("候", 0)?;
    assert!(state.request_save().is_none(), "组合期保存应转入等待");
    assert!(state.save_waiting());

    assert!(
        state
            .finish_save_wait_intent(crate::PublicationOutcome::PlatformConfirmed, 3)
            .is_none(),
        "组合仍活动时不得返回保存意图"
    );
    assert!(!state.save_waiting(), "拒绝后协调器必须退出等待");
    assert_eq!(state.feedback_key(), Some("document.save_failed"));
    assert_eq!(fs::read(&target)?, b"x\n", "组合活动时不得写盘");
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?;
    assert!(document.core().composition().is_some(), "拒绝不得结束组合");
    Ok(())
}

/// 组合期首次另存为建立关联等待；组合自然结束后必须转入迁移运行态，
/// 复制阶段取消仍按既有 `association_active` 语义生效且等待不得二次结算。
#[cfg(target_os = "macos")]
#[test]
fn window_composition_end_migrates_association_and_cancel_stays_available()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_synthetic_recovered(&mut state, "x\n")?;
    {
        let document = state
            .session_mut()
            .and_then(|session| session.document_mut())
            .ok_or("应存在可编辑文档")?;
        let len = document.baseline().source().len();
        document
            .edit_core()?
            .open_block(0..len, SelectionSpec::new(0, 1))?;
        document.edit_core()?.composition_start("候", 0)?;
    }
    let target =
        std::env::temp_dir().join(format!("aline-association-wait-{}.md", std::process::id()));
    assert!(
        state
            .accept_save_target(WriteKind::SaveAs, Ok(Some(target)), 1)
            .is_none(),
        "组合期首次另存为应转入关联等待"
    );
    assert!(state.save_waiting());
    assert_eq!(state.feedback_key(), Some("document.save_waiting"));
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .composition_commit(2)?;

    let Some(super::SaveIntent::Migrate(job)) =
        state.finish_save_wait_intent(crate::PublicationOutcome::PlatformConfirmed, 3)
    else {
        return Err("组合自然结束后关联等待应继续为迁移意图".into());
    };
    assert!(!state.save_waiting(), "迁移复制阶段不得仍处于等待");
    assert!(
        matches!(
            state.save_host,
            super::SaveHost::Running {
                owner: _,
                automatic: false
            }
        ),
        "迁移复制阶段必须进入运行态"
    );
    assert_eq!(state.feedback_key(), None, "进入迁移应清除等待反馈");
    assert!(state.save_cancel_enabled(), "迁移复制阶段取消菜单应可用");
    assert!(state.save_busy());

    // 已结算的等待不得被第二次组合结束重复结算。
    assert!(
        state
            .finish_save_wait_intent(crate::PublicationOutcome::PlatformConfirmed, 4)
            .is_none(),
        "已结算的关联等待不得再次返回意图"
    );
    assert!(
        matches!(
            state.save_host,
            super::SaveHost::Running {
                owner: _,
                automatic: false
            }
        ),
        "重复结算不得改变运行态"
    );
    assert_eq!(state.feedback_key(), None);

    // 迁移复制阶段取消仍走既有 association_active 分支。
    assert!(state.cancel_save_wait());
    assert_eq!(state.feedback_key(), Some("document.save_cancelled"));
    assert!(matches!(state.save_host, super::SaveHost::Idle));
    assert!(!state.save_cancel_enabled());
    assert!(!state.save_busy());
    {
        let document = state
            .session()
            .and_then(|session| session.document())
            .ok_or("应存在恢复文档")?;
        assert!(!document.association_active(), "取消后关联必须结束");
        assert_eq!(document.path(), Path::new("recovered.md"));
    }

    // 迟到的迁移完成不得覆盖取消反馈或改路径。
    let late = job.run();
    assert!(state.association_finished(late, 5).is_none());
    assert_eq!(state.feedback_key(), Some("document.save_cancelled"));
    assert!(matches!(state.save_host, super::SaveHost::Idle));
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_save_request_while_running_is_rejected_and_queue_recovers() -> Result<(), Box<dyn Error>>
{
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-busy")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;

    let job1 = state.request_save().ok_or("首次保存应返回后台工作")?;
    assert!(state.request_save().is_none(), "保存进行中应拒绝再次请求");
    assert_eq!(state.feedback_key(), Some("document.save_busy"));
    let completion = job1.run();
    assert_eq!(
        state.settle_save(state.owner(), completion).feedback,
        Some("document.save_saved")
    );
    assert_eq!(fs::read(&target)?, b"xa\n");

    let job2 = state.request_save().ok_or("结算后队列应可复用")?;
    let completion = job2.run();
    assert_eq!(
        state.settle_save(state.owner(), completion).feedback,
        Some("document.save_saved")
    );
    assert_eq!(fs::read(&target)?, b"xa\n");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_foreign_owner_save_receipt_is_ignored() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-foreign-save")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;

    let job = state.request_save().ok_or("首次保存应返回后台工作")?;
    let completion = job.run();
    let foreign = SessionOwner::new(WindowId::from_value(999), TabId::from_value(1));
    assert_eq!(
        state.settle_save(foreign, completion),
        super::SaveSettlement {
            feedback: None,
            result: None
        },
        "外来标签的写盘回执不得产生反馈"
    );
    assert!(
        matches!(
            state.save_host,
            super::SaveHost::Running {
                owner: _,
                automatic: false
            }
        ),
        "外来标签的写盘回执不得结算运行态"
    );
    assert!(state.save_busy(), "本窗口的保存仍处于在途");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_foreign_owner_external_receipt_is_ignored() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-foreign-external")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    rewrite_window_target_same_mtime(&target)?;

    let job = state
        .request_external_check(super::ExternalCheckIntent::Focus)
        .ok_or("干净文档的 Focus 检查应生成后台工作")?;
    let completion = job.run();
    let foreign = SessionOwner::new(WindowId::from_value(999), TabId::from_value(1));
    assert_eq!(
        state.external_check_finished(foreign, completion, 10),
        super::ExternalHostOutcome::default(),
        "外来标签的外改回执不得产生副作用"
    );
    assert!(
        state.external_checking,
        "外来标签的回执不得结束本窗口的检查"
    );
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| document.external_view().is_none()),
        "外来标签的回执不得在本窗口呈现冲突"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_autosave_success_is_silent_but_manual_save_reports() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-autosave")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;

    let job = state.request_autosave().ok_or("自动保存应生成后台工作")?;
    assert_eq!(state.feedback_key(), None, "自动保存进入执行时不得提示");
    let completion = job.run();
    assert_eq!(
        state.settle_save(state.owner(), completion),
        super::SaveSettlement {
            feedback: None,
            result: Some(crate::document::SaveResult::Saved)
        },
        "自动保存成功必须静默"
    );
    assert_eq!(fs::read(&target)?, b"xa\n", "自动保存应写入磁盘");

    let job = state.request_save().ok_or("手工保存应生成后台工作")?;
    assert_eq!(
        state.settle_save(state.owner(), job.run()),
        super::SaveSettlement {
            feedback: Some("document.save_saved"),
            result: Some(crate::document::SaveResult::Saved)
        },
        "手工保存成功仍须提示"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn formatting_preview_leaves_autosave_and_replacement_document_untouched()
-> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-format-autosave")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"##  title  ##\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, &fs::read(&target)?)?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 5, "X")?;
    let before = window_save_view(&mut state)?;
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?;
    let plan = |parsed: &aline_markdown::Parsed,
                selection: &aline_buffer::SrcSelection,
                context: &aline_edit::EditContext,
                budget| {
        aline_edit::plan_markdown_format(parsed.snapshot(), parsed, selection, context, budget)
    };
    let preview = document
        .edit_core()?
        .prepare_command(plan)?
        .ok_or("应有预览")?;
    assert_eq!(window_save_view(&mut state)?, before);
    drop(preview);
    assert_eq!(window_save_view(&mut state)?, before);

    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?;
    let preview = document
        .edit_core()?
        .prepare_command(plan)?
        .ok_or("应有预览")?;
    let job = state.request_autosave().ok_or("应生成自动保存")?;
    assert_eq!(state.settle_save(state.owner(), job.run()).feedback, None);
    assert_eq!(fs::read(&target)?, b"##  tXitle  ##\n");
    assert_eq!(
        state
            .session_mut()
            .ok_or("missing session")?
            .close_document(),
        crate::CloseDisposition::Closed
    );

    let next = directory.0.join("next.md");
    fs::write(&next, b"# clean\n")?;
    open_window_document(&mut state, &next, b"# clean\n")?;
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在新文档")?;
    let core = document.edit_core()?;
    assert!(core.prepare_command(plan)?.is_none());
    assert!(matches!(
        core.publish_command(&preview, 2),
        Err(crate::DocError::StaleResult | crate::DocError::WrongDocument)
    ));
    assert_eq!(core.buffer_text()?, "# clean\n");
    assert_eq!(core.history_node_count(), 0);
    assert_eq!(fs::read(&next)?, b"# clean\n");
    Ok(())
}

#[test]
fn window_save_without_absolute_target_reports_unavailable() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("fixture.md")])))
        .ok_or("应生成打开工作")?;
    state.read_finished(job.read_with(&Files(b"x\n")), false, |_| Ok(()));
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_some_and(crate::ReadonlyDocument::is_editable),
        "相对路径仍需以可编辑文档打开"
    );
    assert!(state.request_save().is_none());
    assert_eq!(state.feedback_key(), Some("document.save_unavailable"));
    assert!(!state.save_waiting());
    Ok(())
}

#[test]
fn save_job_and_completion_are_send() {
    fn assert_send<T: Send>() {}
    assert_send::<super::SaveJob>();
    assert_send::<super::WriteCompletion>();
}

#[test]
fn window_without_recovery_configuration_never_arms_recovery() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("fixture.md")])))
        .ok_or("应生成打开工作")?;
    let (next, prepared) = state.read_finished(job.read_with(&Files(b"x\n")), false, |_| Ok(()));
    assert!(next.is_none());
    assert_eq!(prepared, Some(()));
    // 未配置恢复：无会话、无计时、无法开始，且无退役任务。
    assert!(state.arm_recovery(0).is_none());
    assert!(state.recovery_poll(0).is_none());
    assert!(state.recovery_start(0).is_none());
    // 取消在无会话文档时同样零副作用。
    state.cancel_recovery();
    assert!(state.take_retired_recoveries().is_empty());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_close_cancels_recovery_and_queues_retire() -> Result<(), Box<dyn Error>> {
    use std::fs;
    use std::sync::Arc;

    use crate::document::{RecoveryRoot, RecoveryStore, UnavailableResources};

    let directory = WindowSaveDir::create("aline-window-recovery")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let root_path = directory.0.join("recovery");
    fs::create_dir(&root_path)?;
    let root = RecoveryRoot::open(&root_path).map_err(|error| format!("{error:?}"))?;
    let store = RecoveryStore::open(root).map_err(|error| format!("{error:?}"))?;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    state
        .configure_recovery(Some(crate::document::RecoveryConfig {
            store: store.clone(),
            resources: Arc::new(UnavailableResources),
        }))
        .ok_or("missing session")?
        .map_err(|error| format!("{error:?}"))?;
    open_window_document(&mut state, &target, b"x\n")?;
    // 打开成功即布防；下一次到期为注入时刻 + 10 秒。
    assert_eq!(state.arm_recovery(0), Some(10_000));
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;

    let job = match state.recovery_start(0) {
        Some(super::RecoveryStart::Prepare(job)) => job,
        other => return Err(format!("期望准备阶段，实际 {other:?}").into()),
    };
    let prepared = job.run();
    let job = match state.recovery_prepared(prepared, 0) {
        Some(super::RecoveryStart::Publish(job)) => job,
        other => return Err(format!("期望发布阶段，实际 {other:?}").into()),
    };
    let settlement = job.run();
    assert_eq!(state.recovery_settled(state.owner(), settlement, 0), None);

    // 撤销后文档重新与保存基线等价，关闭才会获准。
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .undo()?;
    assert!(state.close_window(false), "关闭应获准");
    let retired = state.take_retired_recoveries();
    assert!(!retired.is_empty(), "关闭应排队退役");
    for job in retired {
        job.run();
    }
    // 退役成功后活动谱系应被隐藏；失败会保留谱系供下次扫描（W4-53）。
    let scan = store.scan().map_err(|error| format!("{error:?}"))?;
    assert!(scan.lineages.is_empty(), "关闭退役应隐藏活动谱系");
    assert!(state.arm_recovery(0).is_none());
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_none()
    );
    Ok(())
}

#[test]
fn window_recovery_feedback_is_silent_on_success_and_visible_on_failure() {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    // 成功与正常跳过传 None：保持既有反馈不变。
    state.apply_recovery_feedback(None);
    assert!(state.feedback_key().is_none());
    state.apply_recovery_feedback(Some("document.recovery_failed"));
    assert_eq!(state.feedback_key(), Some("document.recovery_failed"));
    // 后续静默结算不得清除已显示失败。
    state.apply_recovery_feedback(None);
    assert_eq!(state.feedback_key(), Some("document.recovery_failed"));
}

/// 以 "y\n" 替换目标并保留原 mtime；本文件私有，不能复用 persistence 测试实现。
#[cfg(target_os = "macos")]
fn rewrite_window_target_same_mtime(target: &Path) -> Result<(), Box<dyn Error>> {
    use std::fs::{self, FileTimes, OpenOptions};

    let before = fs::metadata(target)?.modified()?;
    fs::write(target, b"y\n")?;
    OpenOptions::new()
        .write(true)
        .open(target)?
        .set_times(FileTimes::new().set_modified(before))?;
    assert_eq!(fs::metadata(target)?.modified()?, before);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_save_conflict_requests_and_presents_external_check() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-external-conflict")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;
    rewrite_window_target_same_mtime(&target)?;

    let job = state.request_save().ok_or("首次保存应返回后台工作")?;
    let completion = job.run();
    assert_eq!(
        state.settle_save(state.owner(), completion).feedback,
        Some("document.save_conflict")
    );
    assert!(
        state.take_external_refresh().is_some(),
        "保存冲突后应排队一次静默外改检查"
    );

    let job = state
        .request_external_check(super::ExternalCheckIntent::Focus)
        .ok_or("冲突后的静默检查应生成后台工作")?;
    let completion = job.run();
    let outcome = state.external_check_finished(state.owner(), completion, 10);
    assert_eq!(outcome.feedback, None, "Focus 检查必须静默");
    assert!(!outcome.refresh);
    assert!(!outcome.start_save);
    let view = state
        .session()
        .and_then(|session| session.document())
        .ok_or("应存在可编辑文档")?
        .external_view()
        .ok_or("应呈现外改冲突")?;
    assert_eq!(view.state, super::ExternalDiskState::Changed);

    assert!(state.request_save().is_none(), "冲突未处理时保存应被拒绝");
    assert_eq!(state.feedback_key(), Some("document.save_conflict"));
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_focus_auto_reload_still_reports_source() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-focus-reload")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    rewrite_window_target_same_mtime(&target)?;

    let job = state
        .request_external_check(super::ExternalCheckIntent::Focus)
        .ok_or("干净文档的 Focus 检查应生成后台工作")?;
    let completion = job.run();
    let outcome = state.external_check_finished(state.owner(), completion, 10);
    assert_eq!(
        outcome.feedback,
        Some("document.external_reloaded"),
        "Ruling W4-33：Focus 自动重载仍须提示来源"
    );
    assert!(outcome.refresh);
    assert!(!outcome.start_save);
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("应存在可编辑文档")?;
    assert_eq!(document.core().buffer_text()?, "y\n");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_external_check_is_silent_without_a_document() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    assert!(
        state
            .request_external_check(super::ExternalCheckIntent::Focus)
            .is_none()
    );
    assert_eq!(state.feedback_key(), None, "Focus 在无文档时必须静默");
    assert!(
        state
            .request_external_check(super::ExternalCheckIntent::Retry)
            .is_none()
    );
    assert_eq!(
        state.feedback_key(),
        Some("document.save_unavailable"),
        "显式入口在无文档时应反馈不可保存"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn window_overwrite_ready_starts_save_and_publishes() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-external-overwrite")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;
    rewrite_window_target_same_mtime(&target)?;

    let job = state.request_save().ok_or("首次保存应返回后台工作")?;
    assert_eq!(
        state.settle_save(state.owner(), job.run()).feedback,
        Some("document.save_conflict")
    );
    state.take_external_refresh();
    let job = state
        .request_external_check(super::ExternalCheckIntent::Focus)
        .ok_or("静默检查应生成后台工作")?;
    state.external_check_finished(state.owner(), job.run(), 10);

    let job = state
        .request_external_check(super::ExternalCheckIntent::Overwrite)
        .ok_or("覆盖检查应生成后台工作")?;
    let outcome = state.external_check_finished(state.owner(), job.run(), 11);
    assert!(outcome.start_save, "OverwriteReady 应触发既有保存");
    assert_eq!(outcome.feedback, None);
    let job = state.request_save().ok_or("覆盖后应允许保存")?;
    assert_eq!(
        state.settle_save(state.owner(), job.run()).feedback,
        Some("document.save_saved")
    );
    assert_eq!(fs::read(&target)?, b"xa\n", "覆盖确认后应发布本地文本");
    Ok(())
}

#[test]
fn conflict_exits_follow_view_state() {
    use std::sync::Arc;

    use super::{ConflictExits, ExternalConflictView, ExternalDiskState, conflict_exits};

    assert_eq!(conflict_exits(false, None), ConflictExits::default());
    assert_eq!(conflict_exits(true, None), ConflictExits::default());
    let changed = ExternalConflictView {
        state: ExternalDiskState::Changed,
        baseline: Arc::from("x\n"),
        local: Arc::from("xa\n"),
        disk: Some(Arc::from("y\n")),
    };
    let exits = conflict_exits(true, Some(&changed));
    assert!(exits.load_disk);
    assert!(exits.overwrite);
    assert!(exits.retry);
    assert!(exits.dismiss);
    let missing = ExternalConflictView {
        state: ExternalDiskState::Missing,
        baseline: Arc::from("x\n"),
        local: Arc::from("xa\n"),
        disk: None,
    };
    let exits = conflict_exits(true, Some(&missing));
    assert!(!exits.load_disk);
    assert!(!exits.overwrite);
    assert!(exits.retry);
    assert!(exits.dismiss);
}

#[test]
fn recovery_slot_reset_rearms_new_timer_and_rejects_old_completion() -> Result<(), Box<dyn Error>> {
    let mut slot = super::recovery_slot::RecoverySlot::new();
    assert!(slot.can_arm());
    let old = slot.begin_timer().ok_or("旧计时槽应可占用")?;
    assert!(!slot.can_arm(), "旧计时占用期间不得重新布防");
    // 替换文档：旧任务槽整体作废，新文档重新布防。
    slot.reset();
    assert!(slot.can_arm());
    let fresh = slot.begin_timer().ok_or("替换后应可重新布防")?;
    assert!(!slot.finish_timer(old), "旧计时完成不得清除新任务");
    assert!(!slot.can_arm(), "新计时仍在，槽不得被旧完成释放");
    assert!(slot.finish_timer(fresh));
    assert!(slot.can_arm());
    Ok(())
}

#[test]
fn recovery_slot_old_work_completion_does_not_clear_new_timer() -> Result<(), Box<dyn Error>> {
    let mut slot = super::recovery_slot::RecoverySlot::new();
    let old_work = slot.begin_work().ok_or("旧工作槽应可占用")?;
    // 替换文档：旧工作代次失效，新文档开始计时。
    slot.reset();
    let fresh = slot.begin_timer().ok_or("替换后应可重新布防")?;
    assert!(!slot.finish_work(old_work), "旧工作完成不得清除新计时槽");
    assert!(!slot.can_arm(), "新计时仍在，槽不得被旧完成释放");
    assert!(slot.finish_timer(fresh));
    assert!(slot.can_arm());
    Ok(())
}

#[test]
fn recovery_slot_close_rejects_late_completions_and_stays_empty() -> Result<(), Box<dyn Error>> {
    let mut slot = super::recovery_slot::RecoverySlot::new();
    let timer = slot.begin_timer().ok_or("关闭前应有计时任务")?;
    let work = slot.begin_work().ok_or("关闭前应有工作任务")?;
    // 关闭窗口：槽整体作废，之后不再布防；任何迟到完成都被拒绝且不占用槽。
    slot.reset();
    assert!(!slot.finish_timer(timer), "关闭后迟到计时完成应被拒绝");
    assert!(!slot.finish_work(work), "关闭后迟到工作完成应被拒绝");
    assert!(slot.can_arm(), "关闭后槽应保持空闲");
    Ok(())
}

// ---- 4.2b 另存为/恢复接线（W4-56/57/58） ----

/// 把只实现 `Debug` 的内部错误折算为测试动态错误。
fn ok<T, E: std::fmt::Debug>(result: Result<T, E>) -> Result<T, Box<dyn Error>> {
    result.map_err(|error| format!("{error:?}").into())
}

fn non_zero(value: u64) -> Result<NonZeroU64, Box<dyn Error>> {
    NonZeroU64::new(value).ok_or_else(|| "代次/身份必须非零".into())
}

fn recovered_identity(value: u64) -> Result<RecoveryDocumentId, Box<dyn Error>> {
    Ok(RecoveryDocumentId::from_raw_for_test(non_zero(value)?))
}

/// 纯合成恢复记录；不触碰存储，用于另存为与恢复面板状态用例。
fn synthetic_recovered(
    source: &str,
    generation: u64,
    path: RecoveredPath,
) -> Result<RecoveredDocument, Box<dyn Error>> {
    Ok(RecoveredDocument {
        document: recovered_identity(1)?,
        generation: non_zero(generation)?,
        path_generation: 7,
        captured_composition: false,
        path,
        anchor_byte: 0,
        head_byte: 0,
        source: source.to_owned(),
        logical_saved: None,
        baseline: None,
        resources: Vec::new(),
    })
}

fn synthetic_restored(
    source: &str,
    generation: u64,
    path: RecoveredPath,
) -> Result<RestoredRecovery, Box<dyn Error>> {
    Ok(RestoredRecovery {
        recovered: synthetic_recovered(source, generation, path)?,
        temp_resources: None,
    })
}

/// 在协调器会话中原子发布一条合成恢复文档。
fn open_synthetic_recovered(
    state: &mut super::NativeOpenCoordinator,
    source: &str,
) -> Result<(), Box<dyn Error>> {
    let restored = synthetic_restored(source, 1, RecoveredPath::Unlinked)?;
    state
        .session_mut()
        .ok_or("missing session")?
        .open_recovered(restored)
        .map_err(|error| format!("{error:?}"))?;
    Ok(())
}

/// 便于对只读/可编辑两种窗口预算复用同一打开路径。
fn coordinator_limits(editable: bool) -> crate::ReadonlyOpenLimits {
    let bytes = 64 * 1024;
    let limits = crate::ReadonlyOpenLimits::new(
        aline_source::StorageBudget::new(bytes),
        crate::DocLimits::new(
            aline_buffer::TextBudget::new(bytes),
            aline_buffer::LineIndexBudget::new(1024),
            aline_buffer::HistoryBudget::new(32, bytes),
        ),
        aline_markdown::ParseConfig::m0(),
        aline_markdown::ParseBudget::m0(),
    );
    if editable {
        limits.with_editing()
    } else {
        limits
    }
}

/// 用内存读取器打开任意路径；不依赖真实文件，可跨平台使用。
fn open_memory_document(
    state: &mut super::NativeOpenCoordinator,
    path: &Path,
    bytes: &[u8],
) -> Result<(), Box<dyn Error>> {
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![path.to_path_buf()])))
        .ok_or("应生成打开工作")?;
    let (next, prepared) = state.read_finished(job.read_with(&Files(bytes)), false, |_| Ok(()));
    assert!(next.is_none());
    assert_eq!(prepared, Some(()));
    assert!(state.take_focus_return());
    Ok(())
}

#[test]
fn unsettled_native_delete_blocks_document_and_window_close() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_memory_document(&mut state, Path::new("fixture.md"), b"ab")?;
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?;
    document
        .edit_core()?
        .open_block(0..2, SelectionSpec::new(0, 0))?;
    let identity = document.input_identity()?;
    let snapshot = document.current_snapshot()?;
    let range = snapshot.text().src_range(0..1)?;
    let job = document
        .edit_core()?
        .prepare_native_delete(&identity, &range, 1)?
        .ok_or("应冻结删除任务")?;
    assert_eq!(document.core().buffer_text()?, "ab", "发布前核心仍干净");
    let document_id = document.core().document_id().clone();
    let closed = std::cell::Cell::new(false);
    assert!(
        state
            .close_document_with(true, |_| closed.set(true))
            .is_err()
    );
    assert!(!closed.get(), "未结算输入不得进入关闭退役回调");
    assert!(!state.close_window(true));
    assert!(!state.closed);
    assert_eq!(state.feedback_key(), Some("document.close_pending_changes"));
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("拒绝后应保留文档")?;
    assert_eq!(document.core().document_id(), &document_id);
    document.edit_core()?.publish_native_input(job.run()?)?;
    assert_eq!(
        document.core().buffer_text()?,
        "b",
        "拒绝关闭后输入仍可发布"
    );
    assert!(
        state.close_document_with(false, |_| ()).is_err(),
        "已发布的脏编辑继续阻止关闭"
    );
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("脏文档应保留")?;
    document.checked_undo()?;
    assert_eq!(document.core().buffer_text()?, "ab");
    assert!(
        state.close_window(false),
        "输入结算且撤销回基线后可正常关闭"
    );
    assert!(state.closed);
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_none()
    );
    Ok(())
}

#[test]
fn unsettled_native_delete_rejects_replacement_without_consuming_input()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_memory_document(&mut state, Path::new("fixture.md"), b"ab")?;
    // 打开候选读取期间，旧文档仍允许接收正文输入。
    let request = state.request_open()?;
    let replacement = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("replacement.md")])))
        .ok_or("应生成替换读取任务")?;
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?;
    document
        .edit_core()?
        .open_block(0..2, SelectionSpec::new(0, 0))?;
    let identity = document.input_identity()?;
    let snapshot = document.current_snapshot()?;
    let range = snapshot.text().src_range(0..1)?;
    let job = document
        .edit_core()?
        .prepare_native_delete(&identity, &range, 1)?
        .ok_or("应冻结删除任务")?;
    let document_id = document.core().document_id().clone();
    let prepared = std::cell::Cell::new(false);
    let (next, candidate) =
        state.read_finished(replacement.read_with(&Files(b"replacement")), true, |_| {
            prepared.set(true);
            Ok(())
        });
    assert!(next.is_none());
    assert!(candidate.is_none());
    assert!(!prepared.get(), "未结算输入不得准备替换视图");
    assert!(
        !state.session().is_some_and(ReadonlySession::is_loading),
        "拒绝须结算已完成的打开请求"
    );
    assert!(!state.reading);
    assert_eq!(state.feedback_key(), Some("document.close_pending_changes"));
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("拒绝后应保留文档")?;
    assert_eq!(document.core().document_id(), &document_id);
    document.edit_core()?.publish_native_input(job.run()?)?;
    assert_eq!(document.core().buffer_text()?, "b");
    document.checked_undo()?;
    open_memory_document(&mut state, Path::new("replacement.md"), b"replacement")?;
    assert_eq!(
        state
            .session()
            .and_then(|session| session.document())
            .ok_or("应成功重试替换")?
            .core()
            .buffer_text()?,
        "replacement"
    );
    Ok(())
}

fn scan_generation(
    value: u64,
    status: RecoveryGenerationStatus,
) -> Result<RecoveryGenerationScan, Box<dyn Error>> {
    Ok(RecoveryGenerationScan {
        generation: non_zero(value)?,
        status,
        payload_bytes: value,
    })
}

fn scan_lineage(
    document: u64,
    disposition: RecoveryLineageDisposition,
    generations: Vec<RecoveryGenerationScan>,
) -> Result<RecoveryLineageScan, Box<dyn Error>> {
    Ok(RecoveryLineageScan {
        document: recovered_identity(document)?,
        disposition,
        retired_through: None,
        generations,
        reservations: Vec::new(),
        defects: Vec::new(),
    })
}

fn synthetic_scan(lineages: Vec<RecoveryLineageScan>) -> RecoveryScan {
    RecoveryScan {
        root_payload_bytes: 0,
        lineages,
        defects: Vec::new(),
    }
}

#[test]
fn installed_startup_scan_preserves_existing_feedback_when_panel_has_none() {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    state.feedback = Some("workspace.preference.root_unavailable");
    assert!(state.install_startup_scan(1, &synthetic_scan(Vec::new())));
    assert_eq!(
        state.feedback_key(),
        Some("workspace.preference.root_unavailable"),
        "成功的空扫描不得清掉启动工作区反馈"
    );
}

#[test]
fn save_as_menu_enabled_only_for_editable_idle_document() -> Result<(), Box<dyn Error>> {
    let mut readonly = super::NativeOpenCoordinator::for_test(coordinator_limits(false));
    assert!(!readonly.save_as_enabled(), "无文档时另存为不可用");
    open_memory_document(&mut readonly, Path::new("fixture.md"), b"x\n")?;
    assert!(!readonly.save_as_enabled(), "只读文档不得另存为");

    let mut editable = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_synthetic_recovered(&mut editable, "x\n")?;
    assert!(editable.save_as_enabled(), "空闲可编辑恢复文档应可另存为");
    editable.save_host = super::SaveHost::Running {
        owner: editable.owner(),
        automatic: false,
    };
    assert!(!editable.save_as_enabled(), "保存执行中不得另存为");
    editable.save_host = super::SaveHost::Idle;
    assert!(editable.save_as_enabled(), "回到空闲后恢复可用性");
    Ok(())
}

#[test]
fn save_as_action_accepts_picked_path_and_rejects_cancel() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_synthetic_recovered(&mut state, "x\n")?;

    let cancelled = state.accept_save_target(WriteKind::SaveAs, Ok(None), 0);
    assert!(cancelled.is_none());
    assert_eq!(state.feedback_key(), Some("document.save_cancelled"));
    assert!(matches!(state.save_host, super::SaveHost::Idle));
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| {
                !document.association_active() && document.path() == Path::new("recovered.md")
            })
    );

    let failed = state.accept_save_target(WriteKind::SaveAs, Err(()), 0);
    assert!(failed.is_none());
    assert_eq!(state.feedback_key(), Some("document.save_target_failed"));
    assert!(matches!(state.save_host, super::SaveHost::Idle));
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| !document.association_active())
    );

    let target =
        std::env::temp_dir().join(format!("aline-save-as-recovered-{}.md", std::process::id()));
    let accepted = state.accept_save_target(WriteKind::SaveAs, Ok(Some(target.clone())), 0);
    assert!(matches!(accepted, Some(super::SaveIntent::Migrate(_))));
    assert!(matches!(
        state.save_host,
        super::SaveHost::Running {
            owner: _,
            automatic: false
        }
    ));
    assert!(state.feedback_key().is_none());
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| document.association_active()),
        "选择目标后关联应处于活动态"
    );
    Ok(())
}

#[test]
fn cancel_association_copy_returns_to_idle_and_ignores_late_completion()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_synthetic_recovered(&mut state, "x\n")?;
    let target = std::env::temp_dir().join(format!(
        "aline-cancel-association-{}.md",
        std::process::id()
    ));

    let job = match state.accept_save_target(WriteKind::SaveAs, Ok(Some(target.clone())), 0) {
        Some(super::SaveIntent::Migrate(job)) => job,
        _ => return Err("选择目标后应进入迁移复制".into()),
    };
    assert!(matches!(
        state.save_host,
        super::SaveHost::Running {
            owner: _,
            automatic: false
        }
    ));
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| document.association_active()),
        "复制阶段关联应活动"
    );
    assert!(state.save_cancel_enabled(), "复制阶段取消菜单应可用");
    assert!(state.save_busy());

    assert!(state.cancel_save_wait());
    assert_eq!(state.feedback_key(), Some("document.save_cancelled"));
    assert!(matches!(state.save_host, super::SaveHost::Idle));
    assert!(!state.save_cancel_enabled());
    assert!(!state.save_busy());
    assert!(state.save_as_enabled(), "取消后应可再次保存");
    {
        let document = state
            .session()
            .and_then(|session| session.document())
            .ok_or("应存在恢复文档")?;
        assert!(!document.association_active());
        assert_eq!(document.path(), Path::new("recovered.md"));
        assert_eq!(document.core().buffer_text()?, "x\n");
    }

    // 迟到的迁移完成不得改路径、清文档或覆盖取消反馈。
    let late = job.run();
    assert!(state.association_finished(late, 1).is_none());
    assert_eq!(state.feedback_key(), Some("document.save_cancelled"));
    assert!(matches!(state.save_host, super::SaveHost::Idle));
    {
        let document = state
            .session()
            .and_then(|session| session.document())
            .ok_or("应存在恢复文档")?;
        assert!(!document.association_active());
        assert_eq!(document.path(), Path::new("recovered.md"));
        assert_eq!(document.core().buffer_text()?, "x\n");
    }

    // 取消后同一目标可再次发起保存，并再次取消回到空闲。
    assert!(matches!(
        state.accept_save_target(WriteKind::SaveAs, Ok(Some(target)), 2),
        Some(super::SaveIntent::Migrate(_))
    ));
    assert!(matches!(
        state.save_host,
        super::SaveHost::Running {
            owner: _,
            automatic: false
        }
    ));
    assert!(state.cancel_save_wait());
    assert!(matches!(state.save_host, super::SaveHost::Idle));
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_some_and(|document| !document.association_active())
    );
    Ok(())
}

#[test]
fn save_as_target_without_home_reports_unavailable() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_synthetic_recovered(&mut state, "x\n")?;
    assert!(state.save_target_plan(None).is_none());
    assert_eq!(state.feedback_key(), Some("document.save_target_failed"));
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("应存在恢复文档")?;
    assert_eq!(document.path(), Path::new("recovered.md"));
    assert!(document.recovered_original_path().is_none());
    assert!(!document.association_active());
    Ok(())
}

#[test]
fn untitled_save_action_requests_target_instead_of_no_target() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_synthetic_recovered(&mut state, "x\n")?;
    assert!(matches!(
        state.request_save_intent(),
        Some(super::SaveIntent::ChooseTarget(WriteKind::Create))
    ));
    assert!(state.feedback_key().is_none());
    assert!(matches!(state.save_host, super::SaveHost::Idle));
    Ok(())
}

#[test]
fn non_composing_save_entries_keep_their_target_selection() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_synthetic_recovered(&mut state, "x\n")?;
    assert!(matches!(
        state.request_save_intent(),
        Some(super::SaveIntent::ChooseTarget(WriteKind::Create))
    ));
    assert!(state.feedback_key().is_none());
    assert!(matches!(state.save_host, super::SaveHost::Idle));
    assert!(matches!(
        state.request_save_as_intent(),
        Some(super::SaveIntent::ChooseTarget(WriteKind::SaveAs))
    ));
    assert!(state.feedback_key().is_none());
    assert!(matches!(state.save_host, super::SaveHost::Idle));
    Ok(())
}

#[cfg(target_os = "macos")]
fn composing_target_state() -> Result<super::NativeOpenCoordinator, Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_synthetic_recovered(&mut state, "x\n")?;
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?;
    let len = document.baseline().source().len();
    let core = document.edit_core()?;
    core.open_block(0..len, SelectionSpec::new(0, 0))?;
    core.composition_start("候", 0)?;
    Ok(state)
}

#[cfg(target_os = "macos")]
#[test]
fn composing_target_entries_wait_then_choose_after_natural_end() -> Result<(), Box<dyn Error>> {
    for kind in [WriteKind::Create, WriteKind::SaveAs] {
        for cancelled in [false, true] {
            let mut state = composing_target_state()?;
            let before = state
                .session()
                .and_then(|session| session.document())
                .ok_or("应存在文档")?
                .core()
                .version();
            let intent = if kind == WriteKind::Create {
                state.request_save_intent()
            } else {
                state.request_save_as_intent()
            };
            assert!(intent.is_none(), "组合期不得立即打开选择器");
            assert_eq!(state.feedback_key(), Some("document.save_waiting"));
            assert!(state.save_waiting() && state.save_cancel_enabled() && state.save_busy());
            let document = state
                .session_mut()
                .and_then(|session| session.document_mut())
                .ok_or("应存在文档")?;
            assert_eq!(document.core().version(), before);
            assert!(!document.association_active());
            document.edit_core()?.composition_update("候选", 1)?;
            let outcome = if cancelled {
                document.edit_core()?.composition_cancel(2)?;
                crate::PublicationOutcome::PlatformCancelled
            } else {
                document.edit_core()?.composition_commit(2)?;
                crate::PublicationOutcome::PlatformConfirmed
            };
            let version = document.core().version();
            assert!(matches!(state.finish_save_wait_intent(outcome, 3),
                Some(super::SaveIntent::ChooseTarget(actual)) if actual == kind));
            assert!(!state.save_waiting());
            assert!(state.save_cancel_enabled() && state.save_busy());
            let request = state.ready_target().ok_or("应存在延后资格")?;
            assert!(state.ready_target_matches(&request));
            assert!(
                state.finish_save_wait_intent(outcome, 4).is_none(),
                "不得重复结算"
            );
            let selection = state
                .begin_target_selection(kind)
                .ok_or("应允许打开位置选择器")?;
            assert!(!state.ready_target_matches(&request), "消费后不得重复打开");
            assert!(
                state
                    .finish_target_selection(&selection, Ok(None), 5)
                    .is_none()
            );
            assert!(!state.save_busy());
            let document = state
                .session()
                .and_then(|session| session.document())
                .ok_or("应存在文档")?;
            assert_eq!(document.core().version(), version, "等待和选择取消不改版本");
            assert_eq!(document.core().undo_depth(), usize::from(!cancelled));
            assert_eq!(document.path(), Path::new("recovered.md"));
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn target_wait_selected_path_saves_latest_confirmed_text() -> Result<(), Box<dyn Error>> {
    let directory = WindowSaveDir::create("aline-target-wait-save")?;
    let target = directory.0.join("confirmed.md");
    let original = directory.0.join("original.md");
    let restored = synthetic_restored(
        "x\n",
        1,
        RecoveredPath::Unix(original.as_os_str().as_encoded_bytes().to_vec()),
    )?;
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    state
        .session_mut()
        .ok_or("missing session")?
        .open_recovered(restored)
        .map_err(|error| format!("{error:?}"))?;
    assert_eq!(
        state.save_target_plan(None),
        super::target_dialog_plan(Some(&original), None)
    );
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?
        .edit_core()?
        .composition_start("候", 0)?;
    assert!(state.request_save_intent().is_none());
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?
        .edit_core()?
        .composition_update("确认", 1)?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?
        .edit_core()?
        .composition_commit(2)?;
    assert!(matches!(
        state.finish_save_wait_intent(crate::PublicationOutcome::PlatformConfirmed, 3),
        Some(super::SaveIntent::ChooseTarget(WriteKind::Create))
    ));
    let request = state
        .begin_target_selection(WriteKind::Create)
        .ok_or("应可打开位置选择器")?;
    let Some(super::SaveIntent::Migrate(job)) =
        state.finish_target_selection(&request, Ok(Some(target.clone())), 4)
    else {
        return Err("选择后应沿既有迁移入口继续".into());
    };
    let Some(super::SaveIntent::Save(job)) = state.association_finished(job.run(), 5) else {
        return Err("迁移后应排入实际保存".into());
    };
    state.settle_save(state.owner(), job.run());
    assert_eq!(std::fs::read(&target)?, "确认x\n".as_bytes());
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("应存在文档")?;
    assert_eq!(document.path(), target);
    assert_eq!(
        document.core().undo_depth(),
        1,
        "等待/选择/保存均不增加历史"
    );
    assert!(!state.save_busy());
    assert_eq!(
        state.save_target_plan(None),
        super::target_dialog_plan(Some(&target), None),
        "后续另存为从已关联目标推导位置与文件名"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn target_wait_cancel_preserves_composition_and_blocks_late_picker() -> Result<(), Box<dyn Error>> {
    let mut state = composing_target_state()?;
    assert!(state.request_save_as_intent().is_none());
    assert!(state.request_save_intent().is_none());
    assert_eq!(state.feedback_key(), Some("document.save_busy"));
    assert!(state.request_autosave().is_none());
    assert!(state.cancel_save_wait());
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?;
    assert!(document.core().composition().is_some());
    assert_eq!(document.core().undo_depth(), 0);
    document.edit_core()?.composition_update("继续", 1)?;
    document.edit_core()?.composition_commit(2)?;
    assert!(
        state
            .finish_save_wait_intent(crate::PublicationOutcome::PlatformConfirmed, 3)
            .is_none()
    );
    assert!(state.ready_target().is_none());
    assert!(!state.save_busy());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn target_ready_cancel_close_and_replacement_reject_deferred_picker() -> Result<(), Box<dyn Error>>
{
    for action in 0..3 {
        let mut state = composing_target_state()?;
        state.request_save_as_intent();
        state
            .session_mut()
            .and_then(|session| session.document_mut())
            .ok_or("应存在文档")?
            .edit_core()?
            .composition_cancel(1)?;
        state.finish_save_wait_intent(crate::PublicationOutcome::PlatformCancelled, 2);
        let request = state.ready_target().ok_or("应存在延后资格")?;
        match action {
            0 => assert!(state.cancel_save_wait()),
            1 => assert!(state.close_document()),
            _ => {
                state.request_open()?;
            }
        }
        assert!(!state.ready_target_matches(&request));
        assert!(!state.save_busy(), "失效资格不得永久阻塞保存");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn target_ready_reenters_wait_when_new_composition_starts_before_defer()
-> Result<(), Box<dyn Error>> {
    let mut state = composing_target_state()?;
    state.request_save_as_intent();
    assert!(
        state
            .finish_save_wait_intent(crate::PublicationOutcome::PlatformConfirmed, 1)
            .is_none()
    );
    assert!(state.save_waiting(), "提前的结束结果不能清除尚活动的等待");
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?
        .edit_core()?
        .composition_cancel(2)?;
    state.finish_save_wait_intent(crate::PublicationOutcome::PlatformCancelled, 3);
    let old = state.ready_target().ok_or("应存在延后资格")?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?
        .edit_core()?
        .composition_start("新", 4)?;
    assert!(state.begin_target_selection(WriteKind::SaveAs).is_none());
    assert!(state.save_waiting(), "新组合期间仍应保留发布意图");
    assert!(!state.ready_target_matches(&old));
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?
        .edit_core()?
        .composition_cancel(5)?;
    assert!(matches!(
        state.finish_save_wait_intent(crate::PublicationOutcome::PlatformCancelled, 6),
        Some(super::SaveIntent::ChooseTarget(WriteKind::SaveAs))
    ));
    assert!(state.begin_target_selection(WriteKind::SaveAs).is_some());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn target_dialog_completion_cannot_attach_to_replacement_document() -> Result<(), Box<dyn Error>> {
    let mut state = composing_target_state()?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?
        .edit_core()?
        .composition_cancel(1)?;
    let old = state
        .begin_target_selection(WriteKind::SaveAs)
        .ok_or("应可选择目标")?;
    state.request_open()?;
    let new = state
        .begin_target_selection(WriteKind::SaveAs)
        .ok_or("应可选择新目标")?;
    assert!(
        state
            .finish_target_selection(&old, Ok(Some(PathBuf::from("/stale.md"))), 2)
            .is_none()
    );
    assert!(
        matches!(&state.save_host, super::SaveHost::ChoosingTarget(current) if current.matches(&new))
    );
    assert!(state.finish_target_selection(&new, Ok(None), 3).is_none());
    assert!(!state.save_busy());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn composing_save_intent_with_target_still_waits_for_natural_end() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-composing-save-target")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 1))?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .composition_start("候", 0)?;

    assert!(
        state.request_save_intent().is_none(),
        "已有目标的保存在组合期仍转入等待"
    );
    assert!(matches!(state.save_host, super::SaveHost::Waiting(_)));
    assert!(state.save_waiting());
    assert_eq!(state.feedback_key(), Some("document.save_waiting"));
    assert_eq!(fs::read(&target)?, b"x\n", "等待不得提前写盘");
    Ok(())
}

#[cfg(target_os = "macos")]
struct RecoveryFixture {
    dir: WindowSaveDir,
    store: RecoveryStore,
}

#[cfg(target_os = "macos")]
impl RecoveryFixture {
    fn new(prefix: &str) -> Result<Self, Box<dyn Error>> {
        use std::fs;

        let dir = WindowSaveDir::create(prefix)?;
        let root_path = dir.0.join("recovery");
        fs::create_dir(&root_path)?;
        let root = ok(RecoveryRoot::open(&root_path))?;
        let store = ok(RecoveryStore::open(root))?;
        Ok(Self { dir, store })
    }

    fn path(&self) -> &Path {
        &self.dir.0
    }

    fn lineage(&self) -> Result<RecoveryDocumentId, Box<dyn Error>> {
        ok(self.store.open_lineage(100))
    }

    fn publish(
        &self,
        document: RecoveryDocumentId,
        source: &str,
        resources: Vec<RecoveryResourceInput>,
    ) -> Result<NonZeroU64, Box<dyn Error>> {
        publish_record(&self.store, document, source, resources)
    }

    fn temp_root(&self) -> Result<TempRoot, Box<dyn Error>> {
        use std::fs;

        let home = self.dir.0.join("home");
        fs::create_dir_all(home.join("Library/Application Support"))?;
        ok(TempRoot::open_or_create(&home))
    }
}

#[cfg(target_os = "macos")]
fn publish_record(
    store: &RecoveryStore,
    document: RecoveryDocumentId,
    source: &str,
    resources: Vec<RecoveryResourceInput>,
) -> Result<NonZeroU64, Box<dyn Error>> {
    let input = RecoveryGenerationInput {
        path_generation: 7,
        captured_composition: false,
        path: crate::document::RecoveryPath::Unlinked,
        anchor_byte: 0,
        head_byte: 0,
        source: source.to_owned(),
        logical_saved: None,
        baseline: None,
        resources,
    };
    let cancellation = Cancellation::new();
    match ok(store.publish(document, input, &cancellation))? {
        RecoveryPublishOutcome::Published { generation, .. } => Ok(generation),
        other => Err(format!("期望 Published，实际 {other:?}").into()),
    }
}

#[cfg(target_os = "macos")]
fn publish_active_recovery(state: &mut super::NativeOpenCoordinator) -> Result<(), Box<dyn Error>> {
    let job = match state.recovery_start(0) {
        Some(super::RecoveryStart::Prepare(job)) => job,
        other => return Err(format!("期望准备阶段，实际 {other:?}").into()),
    };
    let prepared = job.run();
    let job = match state.recovery_prepared(prepared, 0) {
        Some(super::RecoveryStart::Publish(job)) => job,
        other => return Err(format!("期望发布阶段，实际 {other:?}").into()),
    };
    let settlement = job.run();
    state.recovery_settled(state.owner(), settlement, 0);
    Ok(())
}

#[cfg(target_os = "macos")]
fn stage_window_image(
    state: &mut super::NativeOpenCoordinator,
    name: &str,
    bytes: &[u8],
) -> Result<String, Box<dyn Error>> {
    open_window_block(state, SelectionSpec::new(0, 0))?;
    let reference = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .stage_temp_image(name, bytes, 4096)
        .map_err(|error| format!("{error:?}"))?;
    let locator = reference.locator().to_owned();
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .leave_block(1)?;
    Ok(locator)
}

#[cfg(target_os = "macos")]
fn locator_path(root: &TempRoot, locator: &str) -> Option<PathBuf> {
    let rest = locator.strip_prefix("aline-temp:")?;
    let (document, file) = rest.split_once('/')?;
    Some(root.path().join(document).join(file))
}

#[cfg(target_os = "macos")]
fn regular_file_count(path: &Path) -> Result<usize, Box<dyn Error>> {
    let mut count = 0;
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            count += regular_file_count(&entry.path())?;
        } else if metadata.is_file() {
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(target_os = "macos")]
fn configure_window_recovery(
    state: &mut super::NativeOpenCoordinator,
    store: &RecoveryStore,
    root: TempRoot,
) -> Result<(), Box<dyn Error>> {
    state
        .configure_recovery(Some(RecoveryConfig {
            store: store.clone(),
            resources: Arc::new(UnavailableResources),
        }))
        .ok_or("missing session")?
        .map_err(|error| format!("{error:?}"))?;
    state
        .session_mut()
        .ok_or("missing session")?
        .configure_temp_root(Some(root));
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_cancels_autosave_and_recovery_before_release() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let fixture = RecoveryFixture::new("aline-window-close-cancel")?;
    let target = fixture.path().join("notes.md");
    fs::write(&target, b"x\n")?;
    let root = fixture.temp_root()?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    configure_window_recovery(&mut state, &fixture.store, root)?;
    open_window_document(&mut state, &target, b"x\n")?;
    assert_eq!(state.arm_recovery(0), Some(10_000));
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;
    publish_active_recovery(&mut state)?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .undo()?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .note_document_activity(0);
    {
        let document = state
            .session()
            .and_then(|session| session.document())
            .ok_or("应存在可编辑文档")?;
        assert_eq!(document.autosave_deadline(), Some(1_000));
        assert_eq!(document.recovery_deadline(), Some(10_000));
    }

    let observed = state
        .close_document_with(false, |document| {
            (document.autosave_deadline(), document.association_active())
        })
        .map_err(|()| "关闭应获准")?;
    assert_eq!(observed, Some((None, false)));
    let (recoveries, cleanups) = state.take_retired();
    assert!(!recoveries.is_empty(), "关闭应先排队恢复退役");
    assert!(cleanups.is_empty(), "未暂存资源时无清理任务");
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_none()
    );
    assert!(state.arm_recovery(0).is_none());
    for job in recoveries {
        job.run();
    }
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_refusal_does_not_cancel_recovery_or_cleanup() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let fixture = RecoveryFixture::new("aline-window-close-refuse")?;
    let target = fixture.path().join("notes.md");
    fs::write(&target, b"x\n")?;
    let root = fixture.temp_root()?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    configure_window_recovery(&mut state, &fixture.store, root.clone())?;
    open_window_document(&mut state, &target, b"x\n")?;
    assert_eq!(state.arm_recovery(0), Some(10_000));
    let locator = stage_window_image(&mut state, "pic.png", b"png-bytes")?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .note_document_activity(0);

    assert!(state.close_document_with(false, |_| ()).is_err());
    assert_eq!(state.feedback_key(), Some("document.close_pending_changes"));
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_some(),
        "拒绝关闭必须保留文档"
    );
    let (recoveries, cleanups) = state.take_retired();
    assert!(recoveries.is_empty());
    assert!(cleanups.is_empty());
    let document = state
        .session()
        .and_then(|session| session.document())
        .ok_or("应存在可编辑文档")?;
    assert_eq!(document.autosave_deadline(), Some(1_000));
    assert_eq!(document.recovery_deadline(), Some(10_000));
    let resource_path = locator_path(&root, &locator).ok_or("locator 应可解析")?;
    assert!(resource_path.is_file(), "拒绝关闭不得删除临时资源");
    Ok(())
}

/// 组合活动时打开必须只给反馈：原生面板会夺取焦点并打断组合。
#[cfg(target_os = "macos")]
#[test]
fn open_while_composing_reports_pending_without_starting_request() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-open-composing")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 1))?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .composition_start("候", 0)?;
    let before = window_save_view(&mut state)?;

    assert!(
        state.open_blocked_by_composition(),
        "组合活动时必须拒绝打开"
    );
    assert_eq!(state.feedback_key(), Some("document.composition_pending"));
    assert!(!state.take_focus_return(), "拒绝打开不得请求回焦");
    assert_eq!(
        window_save_view(&mut state)?,
        before,
        "拒绝打开不得改变文档"
    );
    let document = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?;
    assert!(
        document.core().composition().is_some(),
        "拒绝打开不得结束组合"
    );

    document.edit_core()?.composition_cancel(2)?;
    assert!(!state.open_blocked_by_composition());
    assert!(
        state.request_open().is_ok(),
        "组合结束后应能正常发起打开，不得残留 Selecting 请求"
    );
    Ok(())
}

/// 保存失败后关闭必须提示可重试/另存为，而不是笼统的「有未结算编辑」。
#[cfg(target_os = "macos")]
#[test]
fn close_after_failed_save_reports_retry_guidance_and_keeps_document() -> Result<(), Box<dyn Error>>
{
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let directory = WindowSaveDir::create("aline-window-close-save-failed")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;

    // 目录不可写时暂存文件创建失败，保存进入 Failed（不是冲突或组合等待）。
    fs::set_permissions(&directory.0, fs::Permissions::from_mode(0o555))?;
    let job = state.request_save().ok_or("首次保存应返回后台工作")?;
    let completion = job.run();
    let settlement = state.settle_save(state.owner(), completion);
    fs::set_permissions(&directory.0, fs::Permissions::from_mode(0o755))?;
    assert_eq!(settlement.feedback, Some("document.save_failed"));

    assert!(
        state.close_document_with(false, |_| ()).is_err(),
        "保存失败后必须拒绝关闭"
    );
    assert_eq!(
        state.feedback_key(),
        Some("document.close_save_failed"),
        "拒绝原因必须指向保存失败及其解除方式"
    );
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_some(),
        "拒绝关闭必须保留文档"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_success_spawns_cleanup_only_after_retirement() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let fixture = RecoveryFixture::new("aline-window-close-cleanup")?;
    let target = fixture.path().join("notes.md");
    fs::write(&target, b"x\n")?;
    let root = fixture.temp_root()?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    configure_window_recovery(&mut state, &fixture.store, root.clone())?;
    open_window_document(&mut state, &target, b"x\n")?;
    assert_eq!(state.arm_recovery(0), Some(10_000));
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;
    publish_active_recovery(&mut state)?;
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .undo()?;
    // 直接暂存资源而不新开输入块：发布时资源尚未写入记录，关闭后的清理
    // 才能验证“退役谱系后删除临时文件”。
    let reference = state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .stage_temp_image("pic.png", b"png-bytes", 4096)
        .map_err(|error| format!("{error:?}"))?;
    let locator = reference.locator().to_owned();
    let resource_path = locator_path(&root, &locator).ok_or("locator 应可解析")?;
    assert!(resource_path.is_file());

    assert!(
        state.close_document_with(false, |_| ()).is_ok(),
        "关闭应获准"
    );
    let (recoveries, cleanups) = state.take_retired();
    assert!(!recoveries.is_empty());
    assert!(!cleanups.is_empty(), "暂存资源应生成清理任务");
    // 先退役恢复谱系，再清理临时资源；清理任务在退役后执行才能删除。
    for job in recoveries {
        job.run();
    }
    let scan = ok(fixture.store.scan())?;
    assert!(
        scan.recoverable_lineages()
            .iter()
            .all(|lineage| lineage.document.directory_name() != locator_document(&locator)),
        "退役后扫描不得再列出该谱系"
    );
    let outcome = cleanups
        .into_iter()
        .map(super::ResourceCleanupJob::run)
        .collect::<Vec<_>>();
    assert_eq!(
        outcome,
        vec![crate::document::CleanupOutcome::Cleaned],
        "退役后清理应成功"
    );
    assert_eq!(
        regular_file_count(root.path())?,
        0,
        "临时根不得残留普通文件"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn locator_document(locator: &str) -> String {
    locator
        .strip_prefix("aline-temp:")
        .and_then(|rest| rest.split_once('/'))
        .map_or_else(String::new, |(document, _)| document.to_owned())
}

#[cfg(target_os = "macos")]
#[test]
fn startup_creates_recovery_dirs_and_scans_once() -> Result<(), Box<dyn Error>> {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let directory = WindowSaveDir::create("aline-window-startup")?;
    let home = directory.0.join("home");
    fs::create_dir_all(home.join("Library/Application Support"))?;
    let runtime = production_recovery_with(Some(&home), true);
    assert!(runtime.config.is_some(), "macOS 注入 HOME 时应启用恢复");
    assert!(runtime.feedback.is_none());
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let store = state
        .install_recovery_runtime(runtime)
        .ok_or("启用后应安装存储")?;

    let recovery_dir = home.join("Library/Application Support/Aline/recovery");
    let temporary_dir = home.join("Library/Application Support/Aline/temporary");
    for path in [&recovery_dir, &temporary_dir] {
        let metadata = fs::metadata(path)?;
        assert!(metadata.is_dir());
        assert_eq!(
            metadata.permissions().mode() & 0o777,
            0o700,
            "生产目录必须为 0700"
        );
        assert_eq!(metadata.uid(), fs::metadata(&home)?.uid());
    }

    // 扫描资格由应用级所有者持有：第一个窗口取得代次，重复申请被拒绝。
    let mut owner = RecoveryOwner::new();
    assert_eq!(owner.begin_scan(), Some(1));
    assert!(owner.begin_scan().is_none(), "扫描只能启动一次");
    let document = ok(store.open_lineage(100))?;
    publish_record(&store, document, "recovered\n", Vec::new())?;
    let scan = ok(store.scan())?;
    assert_eq!(
        owner.finish_scan(1, Ok(scan)),
        RecoveryScanSettle::Installed { generation: 1 }
    );
    let scan = owner.scan().ok_or("安装后应可读取扫描结果")?;
    assert!(state.install_startup_scan(1, scan));
    assert_eq!(state.panel.entries().len(), 1);
    assert!(state.panel.is_visible());
    assert!(!state.install_startup_scan(1, scan), "重复代次不得再次安装");
    assert_eq!(state.panel.entries().len(), 1);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn new_tab_documents_inherit_window_recovery_configuration() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-tab-recovery")?;
    let home = directory.0.join("home");
    fs::create_dir_all(home.join("Library/Application Support"))?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    state
        .install_recovery_runtime(production_recovery_with(Some(&home), true))
        .ok_or("启用后应安装存储")?;

    let first = directory.0.join("first.md");
    fs::write(&first, b"first\n")?;
    open_window_document(&mut state, &first, b"first\n")?;
    assert_eq!(
        state.arm_recovery(0),
        Some(10_000),
        "首标签文档应可布防恢复"
    );

    let second = directory.0.join("second.md");
    fs::write(&second, b"second\n")?;
    assert!(state.prepare_open_target(), "已有文档时应新建承接标签");
    open_window_document(&mut state, &second, b"second\n")?;
    assert_eq!(
        state.arm_recovery(0),
        Some(10_000),
        "新标签的文档必须继承窗口恢复配置"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn startup_scan_failure_allows_retry_without_auto_rescan() -> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-window-scan-retry")?;
    let home = directory.0.join("home");
    fs::create_dir_all(home.join("Library/Application Support"))?;
    let runtime = production_recovery_with(Some(&home), true);
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    state
        .install_recovery_runtime(runtime)
        .ok_or("启用后应安装存储")?;

    let mut owner = RecoveryOwner::new();
    assert_eq!(owner.begin_scan(), Some(1));
    assert_eq!(
        owner.finish_scan(1, Err(crate::document::RecoveryStoreError::InvalidInput)),
        RecoveryScanSettle::Failed
    );
    state.startup_scan_failed();
    assert_eq!(state.feedback_key(), Some("document.recovery_scan_failed"));
    assert_eq!(owner.begin_scan(), Some(2), "失败后应允许再次开始");
    assert!(
        owner.begin_scan().is_none(),
        "同一轮仍只能启动一次，不自动循环重扫"
    );
    Ok(())
}

#[test]
fn recovery_claims_arbitrate_between_windows() -> Result<(), Box<dyn Error>> {
    let document = recovered_identity(1)?;
    let scan = synthetic_scan(vec![scan_lineage(
        1,
        RecoveryLineageDisposition::Active,
        vec![scan_generation(1, RecoveryGenerationStatus::Complete)?],
    )?]);
    let mut owner = RecoveryOwner::new();
    owner.install_scan(scan);

    let mut first = RecoveryClaims::default();
    let mut second = RecoveryClaims::default();
    assert!(first.hold(&mut owner, document).is_ok());
    assert!(owner.holder(document).is_some());
    assert!(
        first.hold(&mut owner, document).is_ok(),
        "本窗重复取得应复用既有认领"
    );
    first.retain(&mut owner, Some(document));
    assert!(owner.holder(document).is_some(), "活动条目保持认领");
    assert!(
        matches!(
            second.hold(&mut owner, document),
            Err(RecoveryClaimOutcome::AlreadyClaimed(_))
        ),
        "另一窗口不得重复认领同一恢复记录"
    );
    first.retain(&mut owner, None);
    assert!(owner.holder(document).is_none(), "非活动条目应释放认领");
    assert!(
        second.hold(&mut owner, document).is_ok(),
        "释放后另一窗口可以认领"
    );
    second.release_all(&mut owner);
    assert!(owner.holder(document).is_none(), "关窗必须归还全部认领");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn startup_without_home_disables_recovery_and_keeps_editing_available() -> Result<(), Box<dyn Error>>
{
    use std::fs;

    let runtime = production_recovery_with(None, true);
    assert!(runtime.config.is_none());
    assert!(runtime.temp_root.is_none());
    assert_eq!(runtime.feedback, Some("document.recovery_disabled"));
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    assert!(state.install_recovery_runtime(runtime).is_none());
    assert_eq!(state.feedback_key(), Some("document.recovery_disabled"));
    assert!(!state.panel.is_visible());

    let directory = WindowSaveDir::create("aline-window-no-home")?;
    let target = directory.0.join("notes.md");
    fs::write(&target, b"x\n")?;
    open_window_document(&mut state, &target, b"x\n")?;
    open_window_block(&mut state, SelectionSpec::new(0, 0))?;
    window_type(&mut state, 1, "a")?;
    let job = state.request_save().ok_or("应返回保存工作")?;
    assert_eq!(
        state.settle_save(state.owner(), job.run()).feedback,
        Some("document.save_saved")
    );
    assert_eq!(fs::read(&target)?, b"xa\n");
    Ok(())
}

#[test]
fn non_macos_runtime_is_disabled_without_side_effects() -> Result<(), Box<dyn Error>> {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let home = std::env::temp_dir().join(format!(
        "aline-non-macos-runtime-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir(&home)?;
    let runtime = production_recovery_with(Some(&home), false);
    let result = {
        assert!(runtime.config.is_none());
        assert!(runtime.temp_root.is_none());
        assert_eq!(runtime.feedback, Some("document.recovery_disabled"));
        assert!(!home.join("Library").exists(), "禁用平台不得创建目录");
        Ok(())
    };
    let _ = fs::remove_dir_all(&home);
    result
}

#[test]
fn startup_scan_lists_only_recoverable_records() -> Result<(), Box<dyn Error>> {
    let scan = synthetic_scan(vec![
        scan_lineage(
            1,
            RecoveryLineageDisposition::Active,
            vec![scan_generation(1, RecoveryGenerationStatus::Complete)?],
        )?,
        scan_lineage(
            2,
            RecoveryLineageDisposition::Active,
            vec![scan_generation(1, RecoveryGenerationStatus::Incomplete)?],
        )?,
        scan_lineage(
            3,
            RecoveryLineageDisposition::Blocked,
            vec![scan_generation(1, RecoveryGenerationStatus::Complete)?],
        )?,
        scan_lineage(
            4,
            RecoveryLineageDisposition::Active,
            vec![scan_generation(1, RecoveryGenerationStatus::UnknownFormat)?],
        )?,
    ]);
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));
    assert_eq!(panel.entries().len(), 1);
    assert_eq!(panel.entries()[0].document, recovered_identity(1)?);
    assert_eq!(panel.unrecoverable(), 3);
    assert!(panel.is_visible());
    Ok(())
}

#[test]
fn startup_scan_reports_unrecoverable_records_without_actions() -> Result<(), Box<dyn Error>> {
    let scan = synthetic_scan(vec![
        scan_lineage(
            2,
            RecoveryLineageDisposition::Active,
            vec![scan_generation(1, RecoveryGenerationStatus::Incomplete)?],
        )?,
        scan_lineage(
            3,
            RecoveryLineageDisposition::Blocked,
            vec![scan_generation(1, RecoveryGenerationStatus::Complete)?],
        )?,
        scan_lineage(
            4,
            RecoveryLineageDisposition::Active,
            vec![scan_generation(1, RecoveryGenerationStatus::UnknownFormat)?],
        )?,
    ]);
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));
    assert!(panel.entries().is_empty(), "不可恢复项不得生成动作行");
    assert_eq!(panel.unrecoverable(), 3);
    assert!(panel.is_visible(), "仅报告也需要可见");
    assert!(panel.confirming().is_none());
    assert!(!panel.is_busy());
    Ok(())
}

#[test]
fn corrupt_latest_generation_lists_earlier_complete_and_reports_defect()
-> Result<(), Box<dyn Error>> {
    let scan = synthetic_scan(vec![scan_lineage(
        1,
        RecoveryLineageDisposition::Active,
        vec![
            scan_generation(1, RecoveryGenerationStatus::Complete)?,
            scan_generation(2, RecoveryGenerationStatus::Corrupt)?,
        ],
    )?]);
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));
    assert_eq!(panel.entries().len(), 1);
    assert_eq!(panel.entries()[0].generation, non_zero(1)?);
    assert_eq!(panel.unrecoverable(), 1, "损坏代只报告不列出");
    let corrupted = non_zero(2)?;
    assert!(
        panel
            .entries()
            .iter()
            .all(|entry| entry.generation != corrupted),
        "不得列出损坏代"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn recovery_panel_restore_reads_latest_complete_generation() -> Result<(), Box<dyn Error>> {
    let fixture = RecoveryFixture::new("aline-panel-restore")?;
    let document = fixture.lineage()?;
    let first = fixture.publish(document, "one\n", Vec::new())?;
    let second = fixture.publish(document, "two\n", Vec::new())?;
    assert!(second > first);
    let scan = ok(fixture.store.scan())?;
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));
    assert_eq!(panel.entries().len(), 1);
    assert_eq!(panel.entries()[0].generation, second);

    let job = match panel.request(
        RecoveryPanelAction::Restore { document },
        &fixture.store,
        None,
    ) {
        RecoveryPanelStep::Read(job) => job,
        _ => return Err("恢复请求应生成读取任务".into()),
    };
    assert_eq!(job.document(), document);
    let stale = RecoveryRestoreCompletion {
        document,
        operation: job.operation().wrapping_add(1),
        result: Ok(synthetic_restored("stale", 1, RecoveredPath::Unlinked)?),
    };
    assert!(matches!(
        panel.restore_finished(stale),
        RecoveryPanelStep::Ignore
    ));
    assert!(panel.is_busy(), "迟到完成不得清除在途状态");

    let completion = job.run();
    let restored = match panel.restore_finished(completion) {
        RecoveryPanelStep::Recovered(restored) => restored,
        _ => return Err("恢复完成应返回已恢复文档".into()),
    };
    assert_eq!(restored.recovered.source, "two\n");
    assert_eq!(
        panel.entries()[0].status,
        RecoveryPanelEntryStatus::Restored
    );
    assert_eq!(panel.feedback_key(), Some("document.recovery_restored"));
    assert!(!panel.is_busy());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn starting_open_invalidates_in_flight_restore_and_cleans_materialized_resources()
-> Result<(), Box<dyn Error>> {
    let fixture = RecoveryFixture::new("aline-panel-invalidate-open")?;
    let document = fixture.lineage()?;
    let root = fixture.temp_root()?;
    let locator = "aline-temp:0000000000000005/0000000000000001.png".to_owned();
    fixture.publish(
        document,
        "img\n",
        vec![RecoveryResourceInput {
            reference: locator,
            bytes: b"img".to_vec(),
        }],
    )?;
    let scan = ok(fixture.store.scan())?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    assert!(state.panel.install_scan(1, &scan));
    let job = match state.panel.request(
        RecoveryPanelAction::Restore { document },
        &fixture.store,
        Some(root.clone()),
    ) {
        RecoveryPanelStep::Read(job) => job,
        _ => return Err("恢复请求应生成读取任务".into()),
    };

    // 用户开始打开（随后关闭）：在飞恢复作废，迟到完成不得接管文档。
    let _request = state.request_open()?;
    assert!(!state.panel.is_busy(), "开始打开必须作废在途恢复");
    assert!(state.close_document_with(false, |_| ()).is_ok());

    let completion = job.run();
    assert!(completion.result.is_ok(), "后台任务仍会完成并物化材料");
    assert_eq!(
        regular_file_count(root.path())?,
        1,
        "完成信封持有材料时文件应存在"
    );
    assert!(matches!(
        state.panel.restore_finished(completion),
        RecoveryPanelStep::Ignore
    ));
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_none(),
        "迟到完成不得重开文档"
    );
    assert_eq!(state.panel.entries().len(), 1);
    assert_eq!(
        state.panel.entries()[0].status,
        RecoveryPanelEntryStatus::Available
    );
    assert_eq!(regular_file_count(root.path())?, 0, "未采纳材料必须清理");
    assert!(
        std::fs::read_dir(root.path())?.next().is_none(),
        "未采纳材料必须删除按文档创建的子目录"
    );
    let scan = ok(fixture.store.scan())?;
    assert_eq!(
        scan.recoverable_lineages()
            .iter()
            .filter(|lineage| lineage.document == document)
            .count(),
        1,
        "失效不得删除记录"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn in_flight_read_makes_recovered_open_busy_and_cleans_materialized_resources()
-> Result<(), Box<dyn Error>> {
    use std::fs;

    let fixture = RecoveryFixture::new("aline-panel-busy")?;
    let document = fixture.lineage()?;
    let root = fixture.temp_root()?;
    let locator = "aline-temp:0000000000000005/0000000000000001.png".to_owned();
    fixture.publish(
        document,
        "img\n",
        vec![RecoveryResourceInput {
            reference: locator,
            bytes: b"img".to_vec(),
        }],
    )?;
    let scan = ok(fixture.store.scan())?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    assert!(state.panel.install_scan(1, &scan));
    let job = match state.panel.request(
        RecoveryPanelAction::Restore { document },
        &fixture.store,
        Some(root.clone()),
    ) {
        RecoveryPanelStep::Read(job) => job,
        _ => return Err("恢复请求应生成读取任务".into()),
    };

    // 读取在飞：选择已受理但尚未完成。
    let target = fixture.path().join("busy.md");
    fs::write(&target, b"x\n")?;
    let request = state.request_open()?;
    assert!(
        state
            .accept_dialog(&request, Ok(Some(vec![target])))
            .is_some()
    );
    assert!(state.session().is_some_and(ReadonlySession::is_loading));

    let completion = job.run();
    let restored = match completion.result {
        Ok(restored) => restored,
        Err(error) => return Err(format!("恢复应成功物化：{error:?}").into()),
    };
    assert_eq!(regular_file_count(root.path())?, 1);
    let result = state
        .session_mut()
        .ok_or("missing session")?
        .open_recovered_with(restored, |_| Ok::<(), ()>(()));
    assert!(matches!(result, Err(RecoveredOpenError::Busy)));
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_none()
    );
    assert_eq!(
        regular_file_count(root.path())?,
        0,
        "Busy 拒绝必须清理未采纳材料"
    );
    assert!(
        fs::read_dir(root.path())?.next().is_none(),
        "Busy 拒绝必须删除按文档创建的子目录"
    );
    let scan = ok(fixture.store.scan())?;
    assert_eq!(
        scan.recoverable_lineages()
            .iter()
            .filter(|lineage| lineage.document == document)
            .count(),
        1,
        "失败不得删除记录"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn adopted_recovered_resources_survive_restore() -> Result<(), Box<dyn Error>> {
    let fixture = RecoveryFixture::new("aline-panel-adopt")?;
    let document = fixture.lineage()?;
    let root = fixture.temp_root()?;
    let locator = "aline-temp:0000000000000005/0000000000000001.png".to_owned();
    fixture.publish(
        document,
        "img\n",
        vec![RecoveryResourceInput {
            reference: locator,
            bytes: b"img".to_vec(),
        }],
    )?;
    let scan = ok(fixture.store.scan())?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    assert!(state.panel.install_scan(1, &scan));
    let job = match state.panel.request(
        RecoveryPanelAction::Restore { document },
        &fixture.store,
        Some(root.clone()),
    ) {
        RecoveryPanelStep::Read(job) => job,
        _ => return Err("恢复请求应生成读取任务".into()),
    };

    let restored = match state.panel.restore_finished(job.run()) {
        RecoveryPanelStep::Recovered(restored) => restored,
        _ => return Err("恢复完成应返回已恢复文档".into()),
    };
    state
        .session_mut()
        .ok_or("missing session")?
        .configure_temp_root(Some(root.clone()));
    let (open, _) = state
        .session_mut()
        .ok_or("missing session")?
        .open_recovered_with(restored, |_| Ok::<(), ()>(()))
        .map_err(|error| format!("恢复文档应采纳：{error:?}"))?;
    assert_eq!(open.resources, 1);
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_some()
    );
    assert_eq!(regular_file_count(root.path())?, 1, "采纳后材料必须保留");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn recovery_panel_restore_failure_keeps_record_and_reports() -> Result<(), Box<dyn Error>> {
    let fixture = RecoveryFixture::new("aline-panel-restore-fail")?;
    let document = fixture.lineage()?;
    let locator = "aline-temp:0000000000000005/0000000000000001.png".to_owned();
    publish_record(
        &fixture.store,
        document,
        "with-image\n",
        vec![RecoveryResourceInput {
            reference: locator,
            bytes: b"img".to_vec(),
        }],
    )?;
    let scan = ok(fixture.store.scan())?;
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));
    let job = match panel.request(
        RecoveryPanelAction::Restore { document },
        &fixture.store,
        None,
    ) {
        RecoveryPanelStep::Read(job) => job,
        _ => return Err("恢复请求应生成读取任务".into()),
    };
    let completion = job.run();
    assert!(matches!(
        completion.result,
        Err(RecoveryRestoreError::Resources(
            ResourceError::UnsupportedPlatform
        ))
    ));
    assert!(matches!(
        panel.restore_finished(completion),
        RecoveryPanelStep::Ignore
    ));
    assert_eq!(panel.entries().len(), 1);
    assert_eq!(
        panel.entries()[0].status,
        RecoveryPanelEntryStatus::Available
    );
    assert_eq!(
        panel.feedback_key(),
        Some("document.recovery_restore_failed")
    );
    assert!(!panel.is_busy());
    let scan = ok(fixture.store.scan())?;
    assert_eq!(
        scan.recoverable_lineages()
            .iter()
            .filter(|lineage| lineage.document == document)
            .count(),
        1,
        "失败必须保留记录"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn recovery_panel_discard_requires_confirmation() -> Result<(), Box<dyn Error>> {
    let fixture = RecoveryFixture::new("aline-panel-discard-confirm")?;
    let document = fixture.lineage()?;
    fixture.publish(document, "keep\n", Vec::new())?;
    let scan = ok(fixture.store.scan())?;
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));

    assert!(matches!(
        panel.request(
            RecoveryPanelAction::RequestDiscard { document },
            &fixture.store,
            None,
        ),
        RecoveryPanelStep::Ignore
    ));
    assert_eq!(panel.confirming(), Some(document));
    assert_eq!(panel.entries().len(), 1);
    assert_eq!(ok(fixture.store.scan())?, scan, "确认前存储不得变化");

    assert!(matches!(
        panel.request(RecoveryPanelAction::CancelDiscard, &fixture.store, None),
        RecoveryPanelStep::Ignore
    ));
    assert!(panel.confirming().is_none());
    assert_eq!(panel.entries().len(), 1);
    assert_eq!(ok(fixture.store.scan())?, scan);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn refused_recovery_claim_abandons_pending_and_cancel_releases_confirmation()
-> Result<(), Box<dyn Error>> {
    let fixture = RecoveryFixture::new("aline-panel-claim")?;
    let document = fixture.lineage()?;
    fixture.publish(document, "one\n", Vec::new())?;
    let scan = ok(fixture.store.scan())?;
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));

    let job = match panel.request(
        RecoveryPanelAction::Restore { document },
        &fixture.store,
        None,
    ) {
        RecoveryPanelStep::Read(job) => job,
        _ => return Err("恢复请求应生成读取任务".into()),
    };
    assert_eq!(panel.active_document(), Some(document), "在途恢复占用认领");
    assert!(
        panel.abandon_pending(job.operation()),
        "编号匹配应撤销在途操作"
    );
    assert!(!panel.is_busy(), "撤销后不得仍在途");
    assert!(panel.active_document().is_none());
    assert!(!panel.abandon_pending(job.operation()), "重复撤销无效");

    assert!(matches!(
        panel.request(
            RecoveryPanelAction::RequestDiscard { document },
            &fixture.store,
            None,
        ),
        RecoveryPanelStep::Ignore
    ));
    assert_eq!(
        panel.active_document(),
        Some(document),
        "丢弃确认态占用认领"
    );
    assert_eq!(panel.cancel_confirmation(), Some(document));
    assert!(panel.confirming().is_none());
    assert!(panel.active_document().is_none(), "取消后释放活动条目");
    assert_eq!(panel.cancel_confirmation(), None);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn recovery_panel_discard_success_hides_after_store_retirement() -> Result<(), Box<dyn Error>> {
    let fixture = RecoveryFixture::new("aline-panel-discard-ok")?;
    let first = fixture.lineage()?;
    fixture.publish(first, "first\n", Vec::new())?;
    let scan = ok(fixture.store.scan())?;
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));

    assert!(matches!(
        panel.request(
            RecoveryPanelAction::RequestDiscard { document: first },
            &fixture.store,
            None,
        ),
        RecoveryPanelStep::Ignore
    ));
    let job = match panel.request(RecoveryPanelAction::ConfirmDiscard, &fixture.store, None) {
        RecoveryPanelStep::Discard(job) => job,
        _ => return Err("确认后应生成丢弃任务".into()),
    };
    let completion = job.run();
    panel.discard_finished(completion);
    assert!(panel.entries().is_empty());
    assert!(panel.feedback_key().is_none());
    let scan = ok(fixture.store.scan())?;
    assert!(
        scan.recoverable_lineages()
            .iter()
            .all(|lineage| lineage.document != first),
        "退役后扫描不得再列出该谱系"
    );

    // `AlreadyRetired` 同样是成功退役；合成完成项验证该分支也移除条目。
    let second = fixture.lineage()?;
    fixture.publish(second, "second\n", Vec::new())?;
    let scan = ok(fixture.store.scan())?;
    assert!(panel.install_scan(2, &scan));
    assert!(matches!(
        panel.request(
            RecoveryPanelAction::RequestDiscard { document: second },
            &fixture.store,
            None,
        ),
        RecoveryPanelStep::Ignore
    ));
    let job = match panel.request(RecoveryPanelAction::ConfirmDiscard, &fixture.store, None) {
        RecoveryPanelStep::Discard(job) => job,
        _ => return Err("确认后应生成丢弃任务".into()),
    };
    let completion = RecoveryDiscardCompletion {
        document: second,
        operation: job.operation(),
        result: Ok(RetireOutcome::AlreadyRetired { through: 0 }),
    };
    panel.discard_finished(completion);
    assert!(panel.entries().is_empty());
    assert!(panel.feedback_key().is_none());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn recovery_panel_discard_failure_keeps_record_and_reports() -> Result<(), Box<dyn Error>> {
    let fixture = RecoveryFixture::new("aline-panel-discard-fail")?;
    let document = fixture.lineage()?;
    fixture.publish(document, "keep\n", Vec::new())?;
    let scan = ok(fixture.store.scan())?;
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));

    assert!(matches!(
        panel.request(
            RecoveryPanelAction::RequestDiscard { document },
            &fixture.store,
            None,
        ),
        RecoveryPanelStep::Ignore
    ));
    let job = match panel.request(RecoveryPanelAction::ConfirmDiscard, &fixture.store, None) {
        RecoveryPanelStep::Discard(job) => job,
        _ => return Err("确认后应生成丢弃任务".into()),
    };
    let lock = ok(fixture.store.hold_owner_lock_for_test(document))?;
    let completion = job.run();
    drop(lock);
    assert!(completion.result.is_err(), "锁占用应使丢弃失败");
    panel.discard_finished(completion);
    assert_eq!(panel.entries().len(), 1, "失败必须保留条目");
    assert_eq!(
        panel.feedback_key(),
        Some("document.recovery_discard_failed")
    );
    assert!(!panel.is_busy());
    let active = fixture
        .path()
        .join("recovery/v1/active")
        .join(document.directory_name());
    assert!(active.is_dir(), "失败不得删除谱系目录");
    assert_eq!(
        ok(fixture.store.scan())?
            .recoverable_lineages()
            .iter()
            .filter(|lineage| lineage.document == document)
            .count(),
        1
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn recovery_panel_discard_is_per_document_without_bulk_entry() -> Result<(), Box<dyn Error>> {
    let fixture = RecoveryFixture::new("aline-panel-per-document")?;
    let first = fixture.lineage()?;
    let second = fixture.lineage()?;
    fixture.publish(first, "first\n", Vec::new())?;
    fixture.publish(second, "second\n", Vec::new())?;
    let scan = ok(fixture.store.scan())?;
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));
    assert_eq!(panel.entries().len(), 2);

    // 穷举面板动作：每个变体至多携带一个文档，不存在批量入口。
    let actions = [
        RecoveryPanelAction::Restore { document: first },
        RecoveryPanelAction::Restore { document: second },
        RecoveryPanelAction::RequestDiscard { document: first },
        RecoveryPanelAction::RequestDiscard { document: second },
        RecoveryPanelAction::ConfirmDiscard,
        RecoveryPanelAction::CancelDiscard,
    ];
    for action in actions {
        match action {
            RecoveryPanelAction::Restore { document }
            | RecoveryPanelAction::RequestDiscard { document } => {
                assert!(document == first || document == second);
            }
            RecoveryPanelAction::ConfirmDiscard | RecoveryPanelAction::CancelDiscard => {}
        }
    }

    assert!(matches!(
        panel.request(
            RecoveryPanelAction::RequestDiscard { document: first },
            &fixture.store,
            None,
        ),
        RecoveryPanelStep::Ignore
    ));
    let job = match panel.request(RecoveryPanelAction::ConfirmDiscard, &fixture.store, None) {
        RecoveryPanelStep::Discard(job) => job,
        _ => return Err("确认后应生成丢弃任务".into()),
    };
    panel.discard_finished(job.run());
    assert_eq!(panel.entries().len(), 1);
    assert_eq!(panel.entries()[0].document, second);
    let scan = ok(fixture.store.scan())?;
    assert!(
        scan.recoverable_lineages()
            .iter()
            .all(|lineage| lineage.document != first)
    );
    assert!(
        scan.recoverable_lineages()
            .iter()
            .any(|lineage| lineage.document == second)
    );

    // 另一条必须重新确认，不会沿用上一条的确认态。
    assert!(matches!(
        panel.request(
            RecoveryPanelAction::RequestDiscard { document: second },
            &fixture.store,
            None,
        ),
        RecoveryPanelStep::Ignore
    ));
    assert_eq!(panel.confirming(), Some(second));
    assert_eq!(panel.entries().len(), 1);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn recovery_panel_marks_restored_record_for_later_discard() -> Result<(), Box<dyn Error>> {
    let fixture = RecoveryFixture::new("aline-panel-restored")?;
    let document = fixture.lineage()?;
    fixture.publish(document, "restored\n", Vec::new())?;
    let scan = ok(fixture.store.scan())?;
    let mut panel = RecoveryPanelState::default();
    assert!(panel.install_scan(1, &scan));
    let job = match panel.request(
        RecoveryPanelAction::Restore { document },
        &fixture.store,
        None,
    ) {
        RecoveryPanelStep::Read(job) => job,
        _ => return Err("恢复请求应生成读取任务".into()),
    };
    assert!(matches!(
        panel.restore_finished(job.run()),
        RecoveryPanelStep::Recovered(_)
    ));
    panel.mark_restored(document);
    assert_eq!(
        panel.entries()[0].status,
        RecoveryPanelEntryStatus::Restored
    );

    assert!(matches!(
        panel.request(
            RecoveryPanelAction::Restore { document },
            &fixture.store,
            None,
        ),
        RecoveryPanelStep::Ignore
    ));
    assert!(matches!(
        panel.request(
            RecoveryPanelAction::RequestDiscard { document },
            &fixture.store,
            None,
        ),
        RecoveryPanelStep::Ignore
    ));
    assert_eq!(panel.confirming(), Some(document), "已恢复条目只允许丢弃");
    Ok(())
}

#[test]
fn media_budget_env_parsing_is_explicit_and_fail_closed() -> Result<(), Box<dyn Error>> {
    let budget = super::parse_media_budget("1048576,16777216,268435456,8").ok_or("合法预算")?;
    assert_eq!(budget.max_source_bytes(), 1_048_576);
    assert_eq!(budget.max_pixels(), 16_777_216);
    assert_eq!(budget.max_decoded_bytes(), 268_435_456);
    assert_eq!(budget.max_frames(), 8);

    for raw in ["", "1,2,3", "1,2,3,4,5", "a,b,c,d", "1,2,3,-1"] {
        assert!(super::parse_media_budget(raw).is_none(), "{raw}");
    }
    Ok(())
}

#[test]
fn chooser_routes_supported_image_extensions_to_preview_without_opening_a_document()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let request = state.request_open()?;
    let outcome =
        state.accept_dialog_routed(&request, Ok(Some(vec![PathBuf::from("photo.PNG")])), true);
    match outcome {
        super::DialogOutcome::Preview(path) => {
            assert_eq!(path, PathBuf::from("photo.PNG"));
        }
        _ => return Err("图片选择应进入预览".into()),
    }
    assert!(state.take_focus_return());
    assert!(state.feedback_key().is_none());
    assert!(!state.session().is_some_and(ReadonlySession::is_loading));
    assert!(
        state
            .session()
            .and_then(ReadonlySession::pending_phase)
            .is_none()
    );
    assert!(
        state
            .session()
            .and_then(|session| session.document())
            .is_none()
    );
    Ok(())
}

#[test]
fn chooser_keeps_markdown_on_the_readonly_document_path() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let request = state.request_open()?;
    let job =
        match state.accept_dialog_routed(&request, Ok(Some(vec![PathBuf::from("notes.md")])), true)
        {
            super::DialogOutcome::Read(job) => job,
            _ => return Err("Markdown 应进入只读读取".into()),
        };
    let (next, prepared) =
        state.read_finished(job.read_with(&Files("# 标题".as_bytes())), false, |_| {
            Ok(())
        });
    assert!(next.is_none());
    assert!(prepared.is_some());
    assert_eq!(
        state
            .session()
            .and_then(|session| session.document())
            .ok_or("missing doc")?
            .path(),
        Path::new("notes.md")
    );
    Ok(())
}

#[test]
fn chooser_reports_disabled_preview_and_cancels_the_pending_open() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let request = state.request_open()?;
    let outcome =
        state.accept_dialog_routed(&request, Ok(Some(vec![PathBuf::from("photo.png")])), false);
    assert!(matches!(outcome, super::DialogOutcome::Rejected));
    assert_eq!(state.feedback_key(), Some("open_error.preview_blocked"));
    assert!(state.take_focus_return());
    assert!(!state.session().is_some_and(ReadonlySession::is_loading));
    assert!(
        state
            .session()
            .and_then(ReadonlySession::pending_phase)
            .is_none()
    );
    Ok(())
}

#[test]
fn chooser_stale_image_selection_does_not_start_a_preview() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let old = state.request_open()?;
    let latest = state.request_open()?;
    let outcome =
        state.accept_dialog_routed(&old, Ok(Some(vec![PathBuf::from("photo.png")])), true);
    assert!(matches!(outcome, super::DialogOutcome::Rejected));
    assert!(!state.take_focus_return());
    assert_eq!(state.feedback_key(), None);
    let job = match state.accept_dialog_routed(&latest, Ok(Some(vec![PathBuf::from("a.md")])), true)
    {
        super::DialogOutcome::Read(job) => job,
        _ => return Err("最新请求仍应可打开 Markdown".into()),
    };
    let (next, prepared) = state.read_finished(job.read_with(&Files(b"A")), false, |_| Ok(()));
    assert!(next.is_none());
    assert!(prepared.is_some());
    Ok(())
}

#[test]
fn chooser_multiple_image_selection_keeps_the_selection_count_error() -> Result<(), Box<dyn Error>>
{
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let request = state.request_open()?;
    let outcome = state.accept_dialog_routed(
        &request,
        Ok(Some(vec![PathBuf::from("a.png"), PathBuf::from("b.png")])),
        true,
    );
    assert!(matches!(outcome, super::DialogOutcome::Rejected));
    assert_eq!(state.feedback_key(), Some("open_error.selection"));
    assert!(state.take_focus_return());
    assert!(!state.session().is_some_and(ReadonlySession::is_loading));
    Ok(())
}

#[test]
fn preview_scroll_maps_pixels_and_lines_to_pan_delta() -> Result<(), Box<dyn Error>> {
    use gpui::{ScrollDelta, point, px};

    let (x, y) = super::preview_scroll_delta(ScrollDelta::Pixels(point(px(12.0), px(-34.0))));
    assert_eq!((x, y), (12.0, -34.0));
    let (x, y) = super::preview_scroll_delta(ScrollDelta::Lines(point(1.0, -2.0)));
    assert_eq!((x, y), (20.0, -40.0));
    Ok(())
}

#[test]
fn coordinator_addresses_its_session_by_owner_identity() -> Result<(), Box<dyn Error>> {
    let state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let owner = state.owner();
    // 单标签阶段也必须经身份寻址，而不是读协调器的单字段。
    let session: Option<&crate::document::ReadonlySession> = state.session();
    assert!(session.is_some(), "本标签应有可寻址会话");
    assert!(state.session_at(owner).is_some());
    let foreign = SessionOwner::new(owner.window(), TabId::from_value(owner.tab().value() + 1));
    assert!(
        state.session_at(foreign).is_none(),
        "外来标签不得借到本窗口会话"
    );
    Ok(())
}

/// 直接建立第二个可编辑会话；不经过窗口的活动标签入口。
#[cfg(target_os = "macos")]
fn open_window_session(
    path: &Path,
    recovery: Option<RecoveryConfig>,
    limits: crate::ReadonlyOpenLimits,
) -> Result<ReadonlySession, Box<dyn Error>> {
    let mut session = ReadonlySession::new(limits);
    if let Some(config) = recovery {
        session
            .configure_recovery(Some(config))
            .map_err(|error| format!("{error:?}"))?;
    }
    let request = session.request_open()?;
    let job = session
        .accept_selection(&request, Some(vec![path.to_path_buf()]))?
        .ok_or("应生成打开工作")?;
    if !matches!(
        session.accept_open(job.run()),
        crate::OpenDisposition::Applied
    ) {
        return Err("打开应成功发布可编辑文档".into());
    }
    Ok(session)
}

/// 指定会话的可见状态；用于证明另一文档未被结算改动。
#[cfg(target_os = "macos")]
fn window_save_view_at(
    state: &mut super::NativeOpenCoordinator,
    owner: SessionOwner,
) -> Result<WindowSaveView, Box<dyn Error>> {
    let document = state
        .session_mut_at(owner)
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?;
    let snapshot = document.current_snapshot()?;
    Ok(WindowSaveView {
        text: snapshot.full_text(aline_buffer::TextBudget::new(super::MAX_DOCUMENT_BYTES))?,
        selection: document.core().current_selection(),
        version: snapshot.version(),
        undo_depth: document.core().undo_depth(),
        history_nodes: document.core().history_node_count(),
    })
}

#[cfg(target_os = "macos")]
#[test]
fn background_autosave_saves_only_its_own_document_and_keeps_the_other_deadline()
-> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-two-autosave")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    fs::write(&a_path, b"x\n")?;
    fs::write(&b_path, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"x\n")?;
    let owner_a = state.owner();
    let owner_b = SessionOwner::new(
        owner_a.window(),
        TabId::from_value(owner_a.tab().value() + 1),
    );
    let session_b = open_window_session(&b_path, None, super::open_limits())?;
    assert!(state.insert_session(owner_b, session_b), "测试身份应唯一");

    for (owner, text) in [(owner_a, "a"), (owner_b, "b")] {
        let document = state
            .session_mut_at(owner)
            .and_then(|session| session.document_mut())
            .ok_or("应存在可编辑文档")?;
        let len = document.baseline().source().len();
        document
            .edit_core()?
            .open_block(0..len, SelectionSpec::new(0, 0))?;
        document.edit_core()?.type_text(1, text, 0)?;
        document.note_document_activity(1_000);
    }
    assert_eq!(
        state.autosave_deadline(),
        Some((owner_a, 2_000)),
        "两个文档各自 1 秒到期，最早者先被调度"
    );
    let b_before = window_save_view_at(&mut state, owner_b)?;

    assert_eq!(
        state.autosave_poll_at(owner_a, 2_000),
        Some(super::AutosaveAction::Fire),
        "A 到期应触发自己的自动保存"
    );
    let job = state
        .request_autosave_at(owner_a)
        .ok_or("A 的自动保存应生成后台工作")?;
    state.settle_save(owner_a, job.run());

    assert_eq!(fs::read(&a_path)?, b"xa\n", "A 应写入自己的文件");
    assert_eq!(fs::read(&b_path)?, b"x\n", "A 的保存不得写 B");
    assert_eq!(
        state.autosave_deadline(),
        Some((owner_b, 2_000)),
        "B 的到期时刻不得被 A 的保存消费"
    );
    assert_eq!(
        window_save_view_at(&mut state, owner_b)?,
        b_before,
        "A 的自动保存不得改变 B 的输入、选区或历史"
    );

    assert_eq!(
        state.autosave_poll_at(owner_b, 2_000),
        Some(super::AutosaveAction::Fire),
        "B 仍应在自己的到期时刻触发"
    );
    let job = state
        .request_autosave_at(owner_b)
        .ok_or("B 的自动保存应生成后台工作")?;
    state.settle_save(owner_b, job.run());
    assert_eq!(fs::read(&b_path)?, b"xb\n", "B 应写入自己的文件");
    assert_eq!(state.autosave_deadline(), None, "两个文档的到期均已消费");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn autosave_deadline_is_rearmed_when_the_save_host_is_busy_with_another_document()
-> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-autosave-host-busy")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    fs::write(&a_path, b"x\n")?;
    fs::write(&b_path, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"x\n")?;
    let owner_a = state.owner();
    let owner_b = SessionOwner::new(
        owner_a.window(),
        TabId::from_value(owner_a.tab().value() + 1),
    );
    let session_b = open_window_session(&b_path, None, super::open_limits())?;
    assert!(state.insert_session(owner_b, session_b), "测试身份应唯一");

    for (owner, text) in [(owner_a, "a"), (owner_b, "b")] {
        let document = state
            .session_mut_at(owner)
            .and_then(|session| session.document_mut())
            .ok_or("应存在可编辑文档")?;
        let len = document.baseline().source().len();
        document
            .edit_core()?
            .open_block(0..len, SelectionSpec::new(0, 0))?;
        document.edit_core()?.type_text(1, text, 0)?;
        document.note_document_activity(1_000);
    }

    // A 到期并占住窗口保存主机，尚未结算。
    assert_eq!(
        state.autosave_poll_at(owner_a, 2_000),
        Some(super::AutosaveAction::Fire),
        "A 到期应触发自己的自动保存"
    );
    let job_a = state
        .request_autosave_at(owner_a)
        .ok_or("A 的自动保存应生成后台工作")?;
    assert!(!state.save_host_idle(), "A 的保存应占用保存主机");

    // B 同一时刻到期：宿主忙不得静默消费到期时刻，必须重新布防。
    assert_eq!(
        state.autosave_poll_at(owner_b, 2_000),
        Some(super::AutosaveAction::NotDue {
            remaining_millis: 1_000
        }),
        "B 的到期在宿主占用时应重新布防并推迟一个防抖窗口"
    );
    assert_eq!(
        state.autosave_deadline(),
        Some((owner_b, 3_000)),
        "B 必须在下一窗口继续尝试，而不是等下一次编辑"
    );

    // A 结算释放宿主后，B 在重新布防的到期时刻保存自己的文件。
    let settlement = state.settle_save(owner_a, job_a.run());
    assert_eq!(
        settlement.result,
        Some(crate::document::SaveResult::Saved),
        "A 的保存应成功"
    );
    assert_eq!(
        state.autosave_poll_at(owner_b, 3_000),
        Some(super::AutosaveAction::Fire),
        "B 应在重新布防的到期时刻触发"
    );
    let job_b = state
        .request_autosave_at(owner_b)
        .ok_or("B 的自动保存应生成后台工作")?;
    state.settle_save(owner_b, job_b.run());
    assert_eq!(fs::read(&b_path)?, b"xb\n", "B 应写入自己的文件");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn background_recovery_fires_per_document_without_touching_the_other() -> Result<(), Box<dyn Error>>
{
    use std::fs;
    use std::sync::Arc;

    use crate::document::{RecoveryRoot, RecoveryStore, UnavailableResources};

    let directory = WindowSaveDir::create("aline-two-recovery")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    fs::write(&a_path, b"x\n")?;
    fs::write(&b_path, b"x\n")?;
    let root_path = directory.0.join("recovery");
    fs::create_dir(&root_path)?;
    let root = RecoveryRoot::open(&root_path).map_err(|error| format!("{error:?}"))?;
    let store = RecoveryStore::open(root).map_err(|error| format!("{error:?}"))?;
    let config = RecoveryConfig {
        store: store.clone(),
        resources: Arc::new(UnavailableResources),
    };

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    state
        .configure_recovery(Some(config.clone()))
        .ok_or("missing session")?
        .map_err(|error| format!("{error:?}"))?;
    open_window_document(&mut state, &a_path, b"x\n")?;
    let owner_a = state.owner();
    let owner_b = SessionOwner::new(
        owner_a.window(),
        TabId::from_value(owner_a.tab().value() + 1),
    );
    let session_b = open_window_session(&b_path, Some(config), super::open_limits())?;
    assert!(state.insert_session(owner_b, session_b), "测试身份应唯一");

    for (owner, text) in [(owner_a, "a"), (owner_b, "b")] {
        let document = state
            .session_mut_at(owner)
            .and_then(|session| session.document_mut())
            .ok_or("应存在可编辑文档")?;
        let len = document.baseline().source().len();
        document
            .edit_core()?
            .open_block(0..len, SelectionSpec::new(0, 0))?;
        document.edit_core()?.type_text(1, text, 0)?;
    }
    let b_before = window_save_view_at(&mut state, owner_b)?;
    assert_eq!(state.arm_recovery_at(owner_a, 0), Some(10_000));
    assert_eq!(state.arm_recovery_at(owner_b, 0), Some(10_000));
    assert_eq!(state.recovery_next(), Some((owner_a, 10_000)));

    assert_eq!(
        state.recovery_poll_at(owner_a, 10_000),
        Some(super::RecoveryAction::Fire),
        "A 到期应只触发 A"
    );
    let job = match state.recovery_start_at(owner_a, 10_000) {
        Some(super::RecoveryStart::Prepare(job)) => job,
        other => return Err(format!("期望准备阶段，实际 {other:?}").into()),
    };
    let prepared = job.run();
    let job = match state.recovery_prepared_at(owner_a, prepared, 10_000) {
        Some(super::RecoveryStart::Publish(job)) => job,
        other => return Err(format!("期望发布阶段，实际 {other:?}").into()),
    };
    let settlement = job.run();
    assert_eq!(state.recovery_settled(owner_a, settlement, 10_000), None);
    let scan = store.scan().map_err(|error| format!("{error:?}"))?;
    assert_eq!(scan.lineages.len(), 1, "只有 A 应产生恢复记录");
    assert_eq!(
        window_save_view_at(&mut state, owner_b)?,
        b_before,
        "A 的恢复不得改变 B 的输入、选区或历史"
    );
    assert_eq!(
        state.recovery_next(),
        Some((owner_b, 10_000)),
        "B 的恢复到期不得被 A 的结算消费"
    );

    assert_eq!(
        state.recovery_poll_at(owner_b, 10_000),
        Some(super::RecoveryAction::Fire)
    );
    let job = match state.recovery_start_at(owner_b, 10_000) {
        Some(super::RecoveryStart::Prepare(job)) => job,
        other => return Err(format!("期望准备阶段，实际 {other:?}").into()),
    };
    let prepared = job.run();
    let job = match state.recovery_prepared_at(owner_b, prepared, 10_000) {
        Some(super::RecoveryStart::Publish(job)) => job,
        other => return Err(format!("期望发布阶段，实际 {other:?}").into()),
    };
    let settlement = job.run();
    assert_eq!(state.recovery_settled(owner_b, settlement, 10_000), None);
    let scan = store.scan().map_err(|error| format!("{error:?}"))?;
    assert_eq!(scan.lineages.len(), 2, "B 的恢复应写入自己的谱系");
    // 每次成功结算只重新布防原文档自己的 10 秒计时；回执落到别的标签会丢失。
    for owner in [owner_a, owner_b] {
        let deadline = state
            .session_at(owner)
            .and_then(|session| session.document())
            .and_then(|document| document.recovery_deadline());
        assert_eq!(
            deadline,
            Some(20_000),
            "结算后该文档应重新布防自己的恢复计时"
        );
    }
    assert_eq!(fs::read(&a_path)?, b"x\n", "恢复不得改写文档文件");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn background_external_check_and_undoable_reload_settle_on_their_own_document()
-> Result<(), Box<dyn Error>> {
    use std::fs;

    let directory = WindowSaveDir::create("aline-two-external")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    fs::write(&a_path, b"x\n")?;
    fs::write(&b_path, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"x\n")?;
    let owner_a = state.owner();
    let owner_b = SessionOwner::new(
        owner_a.window(),
        TabId::from_value(owner_a.tab().value() + 1),
    );
    let session_b = open_window_session(&b_path, None, super::open_limits())?;
    assert!(state.insert_session(owner_b, session_b), "测试身份应唯一");

    for (owner, text) in [(owner_a, "a"), (owner_b, "b")] {
        let document = state
            .session_mut_at(owner)
            .and_then(|session| session.document_mut())
            .ok_or("应存在可编辑文档")?;
        let len = document.baseline().source().len();
        document
            .edit_core()?
            .open_block(0..len, SelectionSpec::new(0, 0))?;
        document.edit_core()?.type_text(1, text, 0)?;
    }
    let a_before = window_save_view_at(&mut state, owner_a)?;

    // 同 size/mtime 外改只发生在后台标签 B 的文件上。
    rewrite_window_target_same_mtime(&b_path)?;
    let job = state
        .request_external_check_at(owner_b, super::ExternalCheckIntent::Focus)
        .ok_or("后台标签的外改检查应生成后台工作")?;
    let outcome = state.external_check_finished(owner_b, job.run(), 10);
    assert_eq!(outcome.feedback, None, "Focus 检查必须静默");
    assert!(!outcome.refresh, "后台标签的检查不得刷新活动视图");
    {
        let document = state
            .session_at(owner_b)
            .and_then(|session| session.document())
            .ok_or("应存在可编辑文档")?;
        assert_eq!(
            document.external_view().ok_or("应呈现外改冲突")?.state,
            super::ExternalDiskState::Changed
        );
        assert!(document.autosave_paused());
        assert_eq!(document.core().buffer_text()?, "x\n");
        assert_eq!(document.core().open_block_draft(), Some("b"));
    }
    assert_eq!(
        window_save_view_at(&mut state, owner_a)?,
        a_before,
        "B 的外改冲突不得改变 A 的输入、选区或历史"
    );

    // 先提交草稿再显式载入，载入前的本地内容进入可撤销历史。
    state
        .session_mut_at(owner_b)
        .and_then(|session| session.document_mut())
        .ok_or("应存在可编辑文档")?
        .edit_core()?
        .commit_open_block(15)?;
    let job = state
        .request_external_check_at(owner_b, super::ExternalCheckIntent::Reload)
        .ok_or("显式载入应生成后台工作")?;
    let outcome = state.external_check_finished(owner_b, job.run(), 20);
    assert_eq!(outcome.feedback, Some("document.external_reloaded"));
    assert!(outcome.refresh);
    {
        let document = state
            .session_at(owner_b)
            .and_then(|session| session.document())
            .ok_or("应存在可编辑文档")?;
        assert_eq!(document.core().buffer_text()?, "y\n");
        assert!(document.external_view().is_none());
        assert!(!document.autosave_paused());
    }
    {
        let document = state
            .session_mut_at(owner_b)
            .and_then(|session| session.document_mut())
            .ok_or("应存在可编辑文档")?;
        document.edit_core()?.undo()?;
        assert!(document.note_history_move(), "撤销越过载入边界应新进入暂停");
        assert_eq!(
            document.core().buffer_text()?,
            "xb\n",
            "撤销应取回载入前的本地内容"
        );
        assert!(document.autosave_paused());
    }
    assert_eq!(
        window_save_view_at(&mut state, owner_a)?,
        a_before,
        "B 的载入与撤销不得改变 A 的输入、选区或历史"
    );
    assert_eq!(fs::read(&a_path)?, b"x\n", "外改检查不得改写 A 的文件");
    assert_eq!(fs::read(&b_path)?, b"y\n", "载入磁盘不得改写 B 的文件");
    Ok(())
}

#[test]
fn opening_a_tab_makes_it_active_and_keeps_previous_sessions_addressable()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let first = state.owner();
    assert_eq!(state.tab_count(), 1);
    assert_eq!(state.active_tab(), Some(first.tab()));

    let second = state.open_tab().ok_or("第二个标签应可建立")?;
    assert_ne!(first, second);
    assert_eq!(state.owner(), second);
    assert_eq!(state.tab_count(), 2);
    assert_eq!(state.active_tab(), Some(second.tab()));
    assert!(state.session_at(first).is_some(), "旧标签会话仍可寻址");
    assert!(state.session_at(second).is_some());

    assert!(state.activate_tab(first.tab()));
    assert_eq!(state.owner(), first);
    assert_eq!(state.active_tab(), Some(first.tab()));
    Ok(())
}

#[test]
fn closing_the_only_tab_leaves_an_empty_window_and_the_next_tab_gets_a_fresh_id()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let first = state.owner();
    assert!(state.close_tab(first.tab()));
    assert_eq!(state.tab_count(), 0);
    assert_eq!(state.active_tab(), None);
    assert!(
        state.session_at(first).is_none(),
        "关闭后迟到回执不得再命中"
    );

    let second = state.open_tab().ok_or("空窗口应可再建标签")?;
    assert_ne!(second.tab(), first.tab(), "标签编号不复用");
    assert_eq!(state.owner(), second);
    assert_eq!(state.tab_count(), 1);
    Ok(())
}

#[test]
fn tab_changes_are_refused_with_feedback_while_an_open_is_in_flight() -> Result<(), Box<dyn Error>>
{
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let first = state.owner();
    let second = state.open_tab().ok_or("第二个标签应可建立")?;

    // 打开任务尚在飞行：旧标签的回执必须仍能落回旧会话，切换与新建都被拒绝。
    state.reading = true;
    assert!(!state.activate_tab(first.tab()));
    assert_eq!(state.owner(), second);
    assert_eq!(state.feedback_key(), Some("document.tab_busy"));
    assert!(state.open_tab().is_none());
    assert_eq!(state.tab_count(), 2);
    Ok(())
}

#[test]
fn locating_an_open_document_returns_its_tab_owner() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let first = state.owner();
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("a.md")])))
        .ok_or("missing read job")?;
    let (next, _) = state.read_finished(job.read_with(&Files(b"A")), false, |_| Ok(()));
    assert!(next.is_none());
    assert_eq!(state.owner_for_path(Path::new("a.md")), Some(first));

    let other = state.open_tab().ok_or("第二个标签应可建立")?;
    assert_ne!(other, first);
    assert_eq!(
        state.owner_for_path(Path::new("a.md")),
        Some(first),
        "定位不随活动标签变化"
    );
    assert_eq!(state.owner_for_path(Path::new("b.md")), None);
    Ok(())
}

#[cfg(unix)]
#[test]
fn save_target_claim_covers_missing_target_and_pending_read_alias() -> Result<(), Box<dyn Error>> {
    let workspace = crate::workspace::test_support::TempWorkspace::create("save-claim")?;
    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    open_synthetic_recovered(&mut state, "x")?;
    let target = workspace.join("first.md");
    let missing = crate::document::resolve_target(&target)?;
    assert!(!state.save_target_taken(missing.key(), None));
    assert!(matches!(
        state.accept_save_target(WriteKind::Create, Ok(Some(target)), 0),
        Some(super::SaveIntent::Migrate(_))
    ));
    assert!(state.save_target_taken(missing.key(), None));

    let original = workspace.join("another.md");
    let alias = workspace.join("alias.md");
    std::fs::write(&original, "A")?;
    std::fs::hard_link(&original, &alias)?;
    state.queue_open_paths([original]);
    assert!(state.save_target_taken(crate::document::resolve_target(&alias)?.key(), None));
    Ok(())
}

#[test]
fn initial_open_keeps_accepted_paths_and_first_rejection() -> Result<(), Box<dyn Error>> {
    let workspace = crate::workspace::test_support::TempWorkspace::create("initial-open")?;
    std::fs::write(workspace.join("ok.md"), b"x")?;
    let inputs = vec![
        std::ffi::OsString::from("missing.md"),
        std::ffi::OsString::from("ok.md"),
    ];
    let initial = super::InitialOpen::from_inputs(&inputs, workspace.path());
    assert_eq!(initial.paths(), [workspace.join("ok.md")].as_slice());
    assert_eq!(initial.first_notice(), Some("open_error.input_missing"));
    Ok(())
}

#[test]
fn initial_open_skips_later_hard_link_aliases() -> Result<(), Box<dyn Error>> {
    let workspace = crate::workspace::test_support::TempWorkspace::create("initial-alias")?;
    let original = workspace.join("note.md");
    std::fs::write(&original, b"x")?;
    let alias = workspace.join("alias.md");
    std::fs::hard_link(&original, &alias)?;
    let inputs = vec![
        std::ffi::OsString::from("note.md"),
        std::ffi::OsString::from("alias.md"),
    ];
    let initial = super::InitialOpen::from_inputs(&inputs, workspace.path());
    assert_eq!(
        initial.paths(),
        [original].as_slice(),
        "同批命令行中的硬链接别名必须按文件身份合并为首个路径"
    );
    Ok(())
}

#[test]
fn window_documents_snapshot_covers_document_and_image_tabs() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let document_tab = state.active_tab().ok_or("缺少首标签")?;
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("note.md")])))
        .ok_or("missing read job")?;
    let (next, _) = state.read_finished(job.read_with(&Files(b"note")), false, |_| Ok(()));
    assert!(next.is_none());
    let image = PathBuf::from("picture.png");
    let image_tab = state
        .open_image_tab(image.clone())
        .ok_or("图片标签应可建立")?;

    assert_eq!(state.window(), WindowId::from_value(0));
    assert_eq!(
        state.open_documents(),
        [(document_tab, PathBuf::from("note.md")), (image_tab, image),],
        "窗口快照必须同时覆盖文档与图片标签，空标签不参与身份比较"
    );
    Ok(())
}

#[test]
fn pending_open_paths_preserve_order_and_requeue_to_front() {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    state.queue_open_paths([PathBuf::from("a.md"), PathBuf::from("b.md")]);
    assert_eq!(state.next_pending_open(), Some(PathBuf::from("a.md")));
    state.requeue_pending_open(PathBuf::from("a.md"));
    assert_eq!(state.next_pending_open(), Some(PathBuf::from("a.md")));
    assert_eq!(state.next_pending_open(), Some(PathBuf::from("b.md")));
    assert_eq!(state.next_pending_open(), None);
}

#[test]
fn adjacent_tab_wraps_forward_and_backward_and_needs_two_tabs() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let first = state.owner();
    assert_eq!(state.adjacent_tab(true), None, "单标签不循环到自身");
    assert_eq!(state.adjacent_tab(false), None);
    let second = state.open_tab().ok_or("第二个标签应可建立")?;
    let third = state.open_tab().ok_or("第三个标签应可建立")?;
    assert_eq!(state.active_tab(), Some(third.tab()));
    assert_eq!(state.adjacent_tab(true), Some(first.tab()));
    assert_eq!(state.adjacent_tab(false), Some(second.tab()));
    assert!(state.activate_tab(second.tab()));
    assert_eq!(state.adjacent_tab(true), Some(third.tab()));
    assert_eq!(state.adjacent_tab(false), Some(first.tab()));
    Ok(())
}

#[test]
fn an_open_target_reuses_an_empty_tab_and_creates_a_revertible_tab_for_a_document()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let first = state.owner();
    // 空标签直接复用，不需要回退目标。
    assert!(state.prepare_open_target());
    assert!(!state.open_in_new_tab());
    assert_eq!(state.tab_count(), 1);

    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("a.md")])))
        .ok_or("missing read job")?;
    state.read_finished(job.read_with(&Files(b"A")), false, |_| Ok(()));

    // 活动标签已有文档：新标签承接打开，失败时回到原标签。
    assert!(state.prepare_open_target());
    assert!(state.open_in_new_tab());
    assert_eq!(state.tab_count(), 2);
    assert_ne!(state.owner(), first);
    assert_eq!(state.revert_open_target(), Some(first.tab()));
    assert_eq!(state.tab_count(), 1);
    assert_eq!(state.owner(), first);
    assert!(!state.open_in_new_tab());
    Ok(())
}

#[test]
fn a_successful_open_in_a_new_tab_keeps_both_documents_and_drops_the_revert_target()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let first = state.owner();
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("a.md")])))
        .ok_or("missing read job")?;
    state.read_finished(job.read_with(&Files(b"A")), false, |_| Ok(()));

    assert!(state.prepare_open_target());
    let second = state.owner();
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![PathBuf::from("b.md")])))
        .ok_or("missing read job")?;
    let (_, prepared) = state.read_finished(job.read_with(&Files(b"B")), false, |_| Ok(()));
    assert!(prepared.is_some(), "新标签的打开应被采纳");
    assert!(!state.open_in_new_tab(), "成功后不再保留回退目标");
    assert_eq!(state.tab_count(), 2);
    assert_eq!(state.owner(), second);
    assert_eq!(state.owner_for_path(Path::new("a.md")), Some(first));
    assert_eq!(state.owner_for_path(Path::new("b.md")), Some(second));
    assert_eq!(state.revert_open_target(), None);
    Ok(())
}

#[test]
fn an_open_target_rebuilds_the_first_tab_after_the_last_tab_closed() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let first = state.owner();
    assert!(state.close_tab(first.tab()));
    assert_eq!(state.tab_count(), 0);

    assert!(state.prepare_open_target());
    assert_eq!(state.tab_count(), 1);
    assert!(!state.open_in_new_tab());
    assert!(
        state
            .active_tab()
            .is_some_and(|tab| tab == state.owner().tab())
    );
    let request = state.request_open()?;
    assert!(
        state.accept_untitled(&request).is_some(),
        "空窗口的新标签可发起新建"
    );
    Ok(())
}

#[test]
fn locating_a_path_matches_its_canonical_form() -> Result<(), Box<dyn Error>> {
    // macOS 的临时目录本身经由符号链接暴露；同一文件的不同词法写法按规范形式合并。
    let dir = std::env::temp_dir().join(format!("aline-tab-locate-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let real = dir.join("a.md");
    std::fs::write(&real, b"A")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let owner = state.owner();
    let request = state.request_open()?;
    let job = state
        .accept_dialog(&request, Ok(Some(vec![real.clone()])))
        .ok_or("missing read job")?;
    state.read_finished(job.read_with(&Files(b"A")), false, |_| Ok(()));

    let alias = dir.join(".").join("a.md");
    assert_eq!(
        state.owner_for_path(&alias),
        Some(owner),
        "别名应定位到原标签"
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn tab_views_report_name_path_and_modified_state_per_tab() -> Result<(), Box<dyn Error>> {
    let directory = WindowSaveDir::create("aline-tab-views")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    std::fs::write(&a_path, b"a\n")?;
    std::fs::write(&b_path, b"b\n")?;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"a\n")?;
    let a_owner = state.owner();
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &b_path, b"b\n")?;
    let b_tab = state.active_tab().ok_or("缺少活动标签")?;

    let views = state.tab_views();
    assert_eq!(views.len(), 2);
    assert_eq!(views[0].name(), Some("a.md"));
    assert_eq!(views[0].path(), Some(a_path.as_path()));
    assert!(!views[0].modified());
    assert!(!views[0].active());
    assert_eq!(views[1].name(), Some("b.md"));
    assert_eq!(views[1].path(), Some(b_path.as_path()));
    assert!(!views[1].modified());
    assert!(views[1].active());
    assert_eq!(views[1].id(), b_tab);

    // 后台标签的编辑只改变该标签的修改标识。
    {
        let document = state
            .session_mut_at(a_owner)
            .and_then(|session| session.document_mut())
            .ok_or("缺少 A 标签会话")?;
        let len = document.baseline().source().len();
        document
            .edit_core()?
            .open_block(0..len, SelectionSpec::new(0, 0))?;
        document.edit_core()?.type_text(1, "x", 0)?;
    }
    let views = state.tab_views();
    assert!(views[0].modified(), "A 标签应显示自己的未保存编辑");
    assert!(!views[1].modified(), "B 标签不得继承 A 的修改标识");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_flow_closes_a_clean_inactive_document_without_switching_active()
-> Result<(), Box<dyn Error>> {
    use super::{CloseFlowAction, CloseScope};

    let directory = WindowSaveDir::create("aline-tab-close")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    std::fs::write(&a_path, b"a\n")?;
    std::fs::write(&b_path, b"b\n")?;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"a\n")?;
    let a_tab = state.active_tab().ok_or("缺少首个标签")?;
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &b_path, b"b\n")?;
    let b_tab = state.active_tab().ok_or("缺少第二个标签")?;
    assert!(state.activate_tab(a_tab));

    assert!(state.begin_close_flow(CloseScope::Current, Some(b_tab)));
    let progress = state.advance_close_flow(false, |_, _| {});
    assert_eq!(progress.closed().len(), 1);
    assert_eq!(progress.closed()[0].tab(), b_tab);
    assert!(!progress.closed()[0].was_active());
    assert!(matches!(progress.action(), CloseFlowAction::Finished(_)));
    assert_eq!(state.tab_count(), 1);
    assert_eq!(
        state.active_tab(),
        Some(a_tab),
        "关闭其它标签不得改变活动项"
    );
    let views = state.tab_views();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].id(), a_tab);
    assert_eq!(views[0].name(), Some("a.md"));
    Ok(())
}

#[test]
fn document_commands_require_an_active_markdown_document() -> Result<(), Box<dyn Error>> {
    let directory = WindowSaveDir::create("aline-window-active-document")?;
    let target = directory.0.join("notes.md");
    std::fs::write(&target, b"# notes\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    assert!(
        !state.has_active_document(),
        "空窗只有空会话，没有可作用的 Markdown 文档"
    );
    open_window_document(&mut state, &target, b"# notes\n")?;
    assert!(state.has_active_document(), "打开的 Markdown 标签承载文档");
    let image = state
        .tabs
        .open_image(PathBuf::from("/tmp/aline-picture.png"))
        .map_err(|error| error.to_string())?;
    assert_eq!(state.active_tab(), Some(image));
    assert!(!state.has_active_document(), "图片标签不承载 Markdown 文档");
    let document_tab = state
        .tabs
        .entries()
        .find(|entry| entry.id() != image)
        .map(|entry| entry.id())
        .ok_or("缺少文档标签")?;
    assert!(state.activate_tab(document_tab));
    assert!(state.has_active_document(), "切回文档标签恢复作用目标");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_flow_closes_an_inactive_image_tab_without_a_session() -> Result<(), Box<dyn Error>> {
    use super::{CloseFlowAction, CloseScope};

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let document_tab = state.active_tab().ok_or("缺少首个标签")?;
    let image = state
        .open_image_tab(PathBuf::from("/tmp/aline-picture.png"))
        .ok_or("应可打开图片标签")?;
    assert_eq!(state.active_tab(), Some(image));
    assert!(state.activate_tab(document_tab), "应可切回文档标签");

    assert!(state.begin_close_flow(CloseScope::Current, Some(image)));
    let progress = state.advance_close_flow(false, |_, _| {});
    assert_eq!(progress.closed().len(), 1);
    assert_eq!(progress.closed()[0].tab(), image);
    assert!(!progress.closed()[0].was_active());
    assert!(matches!(progress.action(), CloseFlowAction::Finished(_)));
    assert_eq!(state.tab_count(), 1);
    assert_eq!(state.active_tab(), Some(document_tab));
    Ok(())
}

/// 在指定身份的文档里制造一次未保存编辑；只用于需要脏标签的关闭用例。
#[cfg(target_os = "macos")]
fn dirty_window_document(
    state: &mut super::NativeOpenCoordinator,
    owner: SessionOwner,
) -> Result<(), Box<dyn Error>> {
    let document = state
        .session_mut_at(owner)
        .and_then(|session| session.document_mut())
        .ok_or("缺少目标标签会话")?;
    let len = document.baseline().source().len();
    document
        .edit_core()?
        .open_block(0..len, SelectionSpec::new(0, 0))?;
    document.edit_core()?.type_text(1, "x", 0)?;
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_flow_prompts_for_a_dirty_tab_and_discard_closes_only_the_hit_tab()
-> Result<(), Box<dyn Error>> {
    use super::{CloseChoice, CloseFlowAction, CloseScope};

    let directory = WindowSaveDir::create("aline-close-flow-discard")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    std::fs::write(&a_path, b"a\n")?;
    std::fs::write(&b_path, b"b\n")?;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"a\n")?;
    let a_tab = state.active_tab().ok_or("缺少 A 标签")?;
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &b_path, b"b\n")?;
    let b_tab = state.active_tab().ok_or("缺少 B 标签")?;
    let b_owner = state.owner();
    dirty_window_document(&mut state, b_owner)?;
    assert!(state.activate_tab(a_tab));

    assert!(state.begin_close_flow(CloseScope::Current, Some(b_tab)));
    let progress = state.advance_close_flow(false, |_, _| {});
    assert!(progress.closed.is_empty(), "询问前不得关闭任何标签");
    assert!(matches!(progress.action, CloseFlowAction::Prompt));
    let prompt = state.close_flow_prompt().ok_or("缺少关闭询问")?;
    assert_eq!(prompt.tab(), b_tab);
    assert_eq!(prompt.name(), Some("b.md"));
    assert_eq!(prompt.path(), Some(b_path.as_path()));

    let progress = state
        .resolve_close_flow(CloseChoice::Discard, false, |_, _| {})
        .ok_or("丢弃后应有推进结果")?;
    assert_eq!(progress.closed.len(), 1);
    assert_eq!(progress.closed[0].tab(), b_tab);
    assert!(!progress.closed[0].was_active());
    assert!(matches!(progress.action, CloseFlowAction::Finished(_)));
    assert_eq!(state.tab_count(), 1);
    assert_eq!(state.active_tab(), Some(a_tab), "非活动关闭不得切换活动项");
    assert!(!state.has_tab(b_tab));
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_flow_cancel_keeps_every_tab_and_releases_the_sequence() -> Result<(), Box<dyn Error>> {
    use super::{CloseChoice, CloseFlowAction, CloseScope, StopReason};

    let directory = WindowSaveDir::create("aline-close-flow-cancel")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    std::fs::write(&a_path, b"a\n")?;
    std::fs::write(&b_path, b"b\n")?;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"a\n")?;
    let a_tab = state.active_tab().ok_or("缺少 A 标签")?;
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &b_path, b"b\n")?;
    let b_tab = state.active_tab().ok_or("缺少 B 标签")?;
    let b_owner = state.owner();
    dirty_window_document(&mut state, b_owner)?;
    assert!(state.activate_tab(a_tab));

    assert!(state.begin_close_flow(CloseScope::Current, Some(b_tab)));
    assert!(matches!(
        state.advance_close_flow(false, |_, _| {}).action,
        CloseFlowAction::Prompt
    ));
    let progress = state
        .resolve_close_flow(CloseChoice::Cancel, false, |_, _| {})
        .ok_or("取消后应有停止结果")?;
    assert!(progress.closed.is_empty());
    assert!(
        matches!(&progress.action, CloseFlowAction::Stopped(_)),
        "应停止而不是完成：{:?}",
        progress.action
    );
    if let CloseFlowAction::Stopped(stopped) = &progress.action {
        assert_eq!(stopped.reason(), StopReason::Cancelled);
        assert_eq!(stopped.tab(), b_tab);
    }
    assert_eq!(state.tab_count(), 2);
    assert_eq!(state.active_tab(), Some(a_tab));
    assert!(state.has_tab(b_tab), "取消必须保留被询问的标签");
    assert!(state.close_flow_prompt().is_none());
    assert!(!state.close_flow_active(), "取消后序列应释放");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_flow_save_step_names_the_requested_tab_and_closes_after_saved()
-> Result<(), Box<dyn Error>> {
    use super::{CloseChoice, CloseFlowAction, CloseScope};
    use crate::close_flow::SaveOutcome;

    let directory = WindowSaveDir::create("aline-close-flow-save")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    std::fs::write(&a_path, b"a\n")?;
    std::fs::write(&b_path, b"b\n")?;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"a\n")?;
    let a_tab = state.active_tab().ok_or("缺少 A 标签")?;
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &b_path, b"b\n")?;
    let b_tab = state.active_tab().ok_or("缺少 B 标签")?;
    let b_owner = state.owner();
    dirty_window_document(&mut state, b_owner)?;
    assert!(state.activate_tab(a_tab));

    assert!(state.begin_close_flow(CloseScope::Current, Some(b_tab)));
    assert!(matches!(
        state.advance_close_flow(false, |_, _| {}).action,
        CloseFlowAction::Prompt
    ));
    let progress = state
        .resolve_close_flow(CloseChoice::Save, false, |_, _| {})
        .ok_or("保存选择应有推进结果")?;
    assert!(
        matches!(&progress.action, CloseFlowAction::Save { .. }),
        "应请求保存：{:?}",
        progress.action
    );
    if let CloseFlowAction::Save { tab, owner } = &progress.action {
        assert_eq!(*tab, b_tab);
        assert_eq!(*owner, b_owner);
    }
    assert_eq!(state.tab_count(), 2, "选择保存后标签仍在，等待写盘结算");

    let progress = state
        .close_flow_save_result(b_owner, SaveOutcome::Saved, false, |_, _| {})
        .ok_or("保存结算应推进关闭序列")?;
    assert_eq!(progress.closed.len(), 1);
    assert_eq!(progress.closed[0].tab(), b_tab);
    assert!(matches!(progress.action, CloseFlowAction::Finished(_)));
    assert_eq!(state.tab_count(), 1);
    assert_eq!(state.active_tab(), Some(a_tab));
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_flow_save_failure_stops_before_later_tabs_and_keeps_them_intact()
-> Result<(), Box<dyn Error>> {
    use super::{CloseChoice, CloseFlowAction, CloseScope, StopReason};
    use crate::close_flow::SaveOutcome;

    let directory = WindowSaveDir::create("aline-close-flow-stop")?;
    let paths = ["a.md", "b.md", "c.md"];
    for name in paths {
        std::fs::write(directory.0.join(name), name)?;
    }

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &directory.0.join(paths[0]), b"a\n")?;
    let a_tab = state.active_tab().ok_or("缺少 A 标签")?;
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &directory.0.join(paths[1]), b"b\n")?;
    let b_tab = state.active_tab().ok_or("缺少 B 标签")?;
    let b_owner = state.owner();
    dirty_window_document(&mut state, b_owner)?;
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &directory.0.join(paths[2]), b"c\n")?;
    let c_tab = state.active_tab().ok_or("缺少 C 标签")?;

    assert!(state.begin_close_flow(CloseScope::All, None));
    let progress = state.advance_close_flow(false, |_, _| {});
    assert_eq!(progress.closed.len(), 1, "干净的首个标签应先关闭");
    assert_eq!(progress.closed[0].tab(), a_tab);
    assert!(matches!(progress.action, CloseFlowAction::Prompt));
    let progress = state
        .resolve_close_flow(CloseChoice::Save, false, |_, _| {})
        .ok_or("应请求保存 B")?;
    assert!(matches!(progress.action, CloseFlowAction::Save { tab, .. } if tab == b_tab));
    let progress = state
        .close_flow_save_result(b_owner, SaveOutcome::Failed, false, |_, _| {})
        .ok_or("保存失败应停止序列")?;
    assert!(
        progress.closed.is_empty(),
        "本次结算没有再关闭标签；此前的关闭已随上一推进上报"
    );
    assert!(
        matches!(&progress.action, CloseFlowAction::Stopped(_)),
        "应停止：{:?}",
        progress.action
    );
    if let CloseFlowAction::Stopped(stopped) = &progress.action {
        assert_eq!(stopped.reason(), StopReason::SaveFailed);
        assert_eq!(stopped.tab(), b_tab);
        assert_eq!(stopped.closed(), [a_tab]);
        assert_eq!(stopped.pending(), [b_tab, c_tab]);
    }
    assert_eq!(state.tab_count(), 2);
    assert!(state.has_tab(b_tab));
    assert!(state.has_tab(c_tab));
    assert_eq!(state.active_tab(), Some(c_tab), "停止不得关闭后续标签");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_flow_stop_feedback_survives_activating_the_focus_tab() -> Result<(), Box<dyn Error>> {
    use super::{CloseChoice, CloseFlowAction, CloseScope, StopReason};
    use crate::close_flow::SaveOutcome;

    let directory = WindowSaveDir::create("aline-close-flow-stop-feedback")?;
    let paths = ["a.md", "b.md", "c.md"];
    for name in paths {
        std::fs::write(directory.0.join(name), name)?;
    }

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &directory.0.join(paths[0]), b"a\n")?;
    let a_tab = state.active_tab().ok_or("缺少 A 标签")?;
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &directory.0.join(paths[1]), b"b\n")?;
    let b_tab = state.active_tab().ok_or("缺少 B 标签")?;
    let b_owner = state.owner();
    dirty_window_document(&mut state, b_owner)?;
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &directory.0.join(paths[2]), b"c\n")?;
    let c_tab = state.active_tab().ok_or("缺少 C 标签")?;

    assert!(state.begin_close_flow(CloseScope::All, None));
    let progress = state.advance_close_flow(false, |_, _| {});
    assert_eq!(progress.closed[0].tab(), a_tab);
    let progress = state
        .resolve_close_flow(CloseChoice::Save, false, |_, _| {})
        .ok_or("应请求保存 B")?;
    assert!(matches!(progress.action, CloseFlowAction::Save { tab, .. } if tab == b_tab));
    let progress = state
        .close_flow_save_result(b_owner, SaveOutcome::Failed, false, |_, _| {})
        .ok_or("保存失败应停止序列")?;
    let CloseFlowAction::Stopped(stopped) = &progress.action else {
        return Err(format!("应停止：{:?}", progress.action).into());
    };
    assert_eq!(stopped.reason(), StopReason::SaveFailed);
    assert_eq!(stopped.focus(), Some(c_tab));

    // 实窗的保存步骤会先把保存目标 B 激活；停止后要再切回聚焦标签 C。
    // `activate_tab` 会清掉旧反馈，所以停止原因必须在切换之后才落下。
    assert!(state.force_activate_tab(b_tab));
    assert_eq!(state.active_tab(), Some(b_tab));
    state.settle_close_flow_stop(stopped);

    assert_eq!(state.active_tab(), Some(c_tab));
    assert_eq!(state.feedback_key(), Some("document.save_failed"));
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn close_flow_blocks_tab_changes_and_a_second_close_sequence() -> Result<(), Box<dyn Error>> {
    use super::CloseScope;

    let directory = WindowSaveDir::create("aline-close-flow-single-queue")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    std::fs::write(&a_path, b"a\n")?;
    std::fs::write(&b_path, b"b\n")?;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"a\n")?;
    let a_tab = state.active_tab().ok_or("缺少 A 标签")?;
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &b_path, b"b\n")?;
    let b_tab = state.active_tab().ok_or("缺少 B 标签")?;
    let b_owner = state.owner();
    dirty_window_document(&mut state, b_owner)?;
    assert!(state.activate_tab(a_tab));

    assert!(state.begin_close_flow(CloseScope::Current, Some(b_tab)));
    assert_eq!(
        state.tab_change_blocker(),
        Some("document.tab_busy"),
        "关闭序列是单队列，询问期间禁止切换或再开标签"
    );
    assert!(
        !state.begin_close_flow(CloseScope::All, None),
        "不得并行第二个关闭序列"
    );
    assert!(!state.activate_tab(b_tab), "询问期间不得切换标签");
    assert_eq!(state.feedback_key(), Some("document.tab_busy"));
    assert!(state.open_tab().is_none(), "询问期间不得新建标签");

    assert!(matches!(
        state.advance_close_flow(false, |_, _| {}).action(),
        super::CloseFlowAction::Prompt
    ));
    state
        .resolve_close_flow(super::CloseChoice::Cancel, false, |_, _| {})
        .ok_or("取消应结束询问")?;
    assert_eq!(state.tab_change_blocker(), None, "取消后恢复标签切换");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn finalize_release_retires_clean_sessions_and_keeps_dirty_documents() -> Result<(), Box<dyn Error>>
{
    use super::CloseScope;

    let directory = WindowSaveDir::create("aline-finalize-release")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    std::fs::write(&a_path, b"a\n")?;
    std::fs::write(&b_path, b"b\n")?;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"a\n")?;
    let a_owner = state.owner();
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &b_path, b"b\n")?;
    let b_owner = state.owner();
    dirty_window_document(&mut state, b_owner)?;

    state.finalize_release();
    assert!(state.closed, "平台释放必须结算协调器");
    assert!(
        state
            .session_at(a_owner)
            .and_then(ReadonlySession::document)
            .is_none(),
        "干净文档可安全退役恢复材料"
    );
    assert!(
        state
            .session_at(b_owner)
            .and_then(ReadonlySession::document)
            .is_some(),
        "未保存文档必须原样保留给下次启动恢复"
    );
    assert!(!state.close_flow_active(), "释放时丢弃未完成的关闭序列");
    assert!(
        !state.begin_close_flow(CloseScope::Current, None),
        "已结算窗口不得再开始关闭序列"
    );
    Ok(())
}

#[test]
fn activating_an_image_tab_switches_the_document_session_out_and_back() -> Result<(), Box<dyn Error>>
{
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let document_tab = state.active_tab().ok_or("缺少首个标签")?;
    let document_owner = state.owner();
    let image = state
        .open_image_tab(PathBuf::from("/tmp/aline-picture.png"))
        .ok_or("应可打开图片标签")?;

    assert_eq!(state.active_tab(), Some(image));
    assert_eq!(state.owner(), document_owner, "图片标签不改变后台文档身份");
    assert_eq!(state.tab_kind(image), Some(super::TabKind::Image));
    assert!(state.session().is_none(), "图片标签没有活动文档会话");
    assert!(
        state.session_at(document_owner).is_some(),
        "后台文档会话仍可寻址"
    );

    assert!(state.activate_tab(document_tab));
    assert_eq!(state.owner(), document_owner);
    assert!(state.session().is_some(), "切回文档标签恢复活动会话");

    assert!(state.activate_tab(image));
    assert!(state.session().is_none());
    Ok(())
}

#[test]
fn opening_the_same_image_path_reuses_its_tab() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let document_tab = state.active_tab().ok_or("缺少首个标签")?;
    let first = state
        .open_image_tab(PathBuf::from("/tmp/aline-a.png"))
        .ok_or("应可打开甲图")?;
    let second = state
        .open_image_tab(PathBuf::from("/tmp/aline-b.png"))
        .ok_or("应可打开乙图")?;
    let again = state
        .open_image_tab(PathBuf::from("/tmp/aline-a.png"))
        .ok_or("应可重新定位甲图")?;

    assert_ne!(first, second);
    assert_eq!(again, first, "同一路径只保留一个图片标签");
    assert_eq!(state.tab_count(), 3);
    assert_eq!(state.active_tab(), Some(first));
    assert_eq!(state.tab_kind(first), Some(super::TabKind::Image));
    assert_eq!(state.tab_kind(second), Some(super::TabKind::Image));
    assert_eq!(state.tab_kind(document_tab), Some(super::TabKind::Document));
    Ok(())
}

#[test]
fn opening_from_an_image_tab_creates_a_markdown_target_and_reverts_to_the_image()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let image = state
        .open_image_tab(PathBuf::from("/tmp/aline-a.png"))
        .ok_or("应可打开图片标签")?;

    assert!(state.prepare_open_target());
    let target = state.active_tab().ok_or("缺少临时标签")?;
    assert_ne!(target, image);
    assert_eq!(state.tab_kind(target), Some(super::TabKind::Document));
    assert!(state.session().is_some(), "临时标签必须承接打开请求");

    assert_eq!(state.revert_open_target(), Some(image));
    assert_eq!(state.active_tab(), Some(image));
    assert!(state.session().is_none());
    assert_eq!(state.tab_count(), 2, "回退后只移除临时标签");
    Ok(())
}

#[test]
fn rejected_open_from_an_image_tab_keeps_the_blocking_feedback() -> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let image = state
        .open_image_tab(PathBuf::from("/tmp/aline-a.png"))
        .ok_or("应可打开图片标签")?;
    assert!(state.prepare_open_target());
    assert_ne!(state.active_tab(), Some(image), "打开意图先落到临时标签");

    let request = state.request_open()?;
    let outcome =
        state.accept_dialog_routed(&request, Ok(Some(vec![PathBuf::from("photo.png")])), false);
    assert!(matches!(outcome, super::DialogOutcome::Rejected));
    assert_eq!(state.feedback_key(), Some("open_error.preview_blocked"));

    assert_eq!(state.revert_open_target(), Some(image));
    assert_eq!(state.active_tab(), Some(image));
    assert_eq!(
        state.feedback_key(),
        Some("open_error.preview_blocked"),
        "回退到图片标签不得吞掉拦截说明"
    );
    assert_eq!(state.tab_count(), 2, "回退只移除临时标签");
    Ok(())
}

#[test]
fn blocked_open_reverts_past_a_later_image_tab_without_losing_the_feedback()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let document_owner = state.owner();
    let alpha = state
        .open_image_tab(PathBuf::from("/tmp/aline-a.png"))
        .ok_or("应可打开甲图")?;
    let beta = state
        .open_image_tab(PathBuf::from("/tmp/aline-b.png"))
        .ok_or("应可打开乙图")?;
    // 驱动脚本的真实顺序：切回甲图后再尝试打开，右侧仍有乙图。
    assert!(state.activate_tab(alpha));
    assert!(state.prepare_open_target());
    let request = state.request_open()?;
    let outcome =
        state.accept_dialog_routed(&request, Ok(Some(vec![PathBuf::from("gamma.png")])), false);
    assert!(matches!(outcome, super::DialogOutcome::Rejected));
    assert_eq!(state.feedback_key(), Some("open_error.preview_blocked"));

    assert_eq!(state.revert_open_target(), Some(alpha));
    assert_eq!(
        state.active_tab(),
        Some(alpha),
        "回退必须落在打开前的图片标签"
    );
    assert_eq!(state.tab_count(), 3, "回退只移除临时标签");
    assert_eq!(
        state.feedback_key(),
        Some("open_error.preview_blocked"),
        "右邻标签存在时回退也不得吞掉拦截说明"
    );
    assert_eq!(
        state.owner(),
        document_owner,
        "owner 仍指向最后的 Markdown 标签"
    );
    assert_eq!(state.tab_kind(beta), Some(super::TabKind::Image));
    Ok(())
}

#[test]
fn closing_the_active_image_tab_needs_no_session_and_focuses_the_document()
-> Result<(), Box<dyn Error>> {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let document_tab = state.active_tab().ok_or("缺少首个标签")?;
    let image = state
        .open_image_tab(PathBuf::from("/tmp/aline-a.png"))
        .ok_or("应可打开图片标签")?;

    assert!(state.close_tab(image));
    assert_eq!(state.active_tab(), Some(document_tab));
    assert!(state.session().is_some());
    assert_eq!(state.tab_count(), 1);
    Ok(())
}

/// 关闭序列读取的标签状态：每个标签按自己的内容类别与会话就绪度分级，
/// 组合优先于未保存差异，未知标签不产生状态。
#[test]
fn tab_condition_reads_each_tabs_own_close_state() -> Result<(), Box<dyn Error>> {
    use crate::TabCondition;

    let mut state = super::NativeOpenCoordinator::for_test(coordinator_limits(true));
    let document_tab = state.owner().tab();
    assert_eq!(
        state.tab_condition_at(document_tab),
        Some(TabCondition::Clean),
        "空 Markdown 标签没有文档，直接可关"
    );

    open_memory_document(&mut state, Path::new("fixture.md"), b"ab")?;
    assert_eq!(
        state.tab_condition_at(document_tab),
        Some(TabCondition::Clean),
        "刚打开的文档与基线一致"
    );

    // 组合输入优先于未保存差异：等待组合结束，而不是弹询问。
    {
        let document = state
            .session_mut()
            .and_then(|session| session.document_mut())
            .ok_or("应存在文档")?;
        document
            .edit_core()?
            .open_block(0..2, SelectionSpec::new(0, 0))?;
        document.edit_core()?.type_text(1, "x", 0)?;
    }
    assert_eq!(
        state.tab_condition_at(document_tab),
        Some(TabCondition::NeedsDecision)
    );
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("应存在文档")?
        .edit_core()?
        .composition_start("候", 1)?;
    assert_eq!(
        state.tab_condition_at(document_tab),
        Some(TabCondition::Composing),
        "组合优先于未保存差异"
    );
    {
        let document = state
            .session_mut()
            .and_then(|session| session.document_mut())
            .ok_or("应存在组合文档")?;
        document.edit_core()?.composition_cancel(2)?;
        document.checked_undo()?;
    }
    assert_eq!(
        state.tab_condition_at(document_tab),
        Some(TabCondition::Clean),
        "取消组合并撤销后重新可关"
    );

    // 让文档带未保存差异，再打开图片标签：非活动文档仍按自己的会话分级。
    {
        let document = state
            .session_mut()
            .and_then(|session| session.document_mut())
            .ok_or("应存在文档")?;
        document.edit_core()?.type_text(1, "y", 0)?;
    }
    let image = state
        .open_image_tab(PathBuf::from("photo.png"))
        .ok_or("应可打开图片标签")?;
    assert_eq!(state.active_tab(), Some(image));
    assert_eq!(
        state.tab_condition_at(image),
        Some(TabCondition::Clean),
        "图片标签没有草稿与恢复材料"
    );
    assert_eq!(
        state.tab_condition_at(document_tab),
        Some(TabCondition::NeedsDecision),
        "非活动文档仍按自己的会话分级"
    );
    assert_eq!(
        state.tab_condition_at(TabId::from_value(9_999)),
        None,
        "未知标签不产生状态"
    );
    let empty = state.open_tab().ok_or("应可再建空标签")?;
    assert_eq!(
        state.tab_condition_at(empty.tab()),
        Some(TabCondition::Clean),
        "空标签没有文档，直接可关"
    );
    Ok(())
}

/// 在途保存属于会话级“未结算”，关闭序列必须等待而不是询问或直接关闭。
#[cfg(target_os = "macos")]
#[test]
fn tab_condition_reports_an_in_flight_save_as_unsettled() -> Result<(), Box<dyn Error>> {
    let directory = WindowSaveDir::create("aline-tab-condition-save")?;
    let target = directory.0.join("a.md");
    std::fs::write(&target, b"x\n")?;
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &target, b"x\n")?;
    let owner = state.owner();

    let job = state.request_save().ok_or("干净文档应可发起保存")?;
    assert_eq!(
        state.tab_condition_at(owner.tab()),
        Some(crate::TabCondition::Unsettled),
        "在途保存先等结算"
    );
    assert_eq!(
        state.settle_save(owner, job.run()).feedback,
        Some("document.save_saved")
    );
    assert_eq!(
        state.tab_condition_at(owner.tab()),
        Some(crate::TabCondition::Clean),
        "保存结算后重新可关"
    );
    Ok(())
}

/// 关闭序列执行的标签动作：就绪走常规关闭，未保存差异按已选的放弃处理，
/// 组合或未结算状态保持标签不动。
#[cfg(target_os = "macos")]
#[test]
fn close_flow_discards_dirty_inactive_and_waits_for_composition_before_closing_active()
-> Result<(), Box<dyn Error>> {
    use super::{CloseChoice, CloseFlowAction, CloseScope};

    let directory = WindowSaveDir::create("aline-flow-close-tab")?;
    let a_path = directory.0.join("a.md");
    let b_path = directory.0.join("b.md");
    std::fs::write(&a_path, b"a\n")?;
    std::fs::write(&b_path, b"b\n")?;

    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    open_window_document(&mut state, &a_path, b"a\n")?;
    let a_tab = state.active_tab().ok_or("缺少首个标签")?;
    assert!(state.prepare_open_target());
    open_window_document(&mut state, &b_path, b"b\n")?;
    let b_tab = state.active_tab().ok_or("缺少第二个标签")?;
    let b_owner = state.owner();
    {
        let document = state
            .session_mut_at(b_owner)
            .and_then(|session| session.document_mut())
            .ok_or("缺少 B 标签会话")?;
        let len = document.baseline().source().len();
        document
            .edit_core()?
            .open_block(0..len, SelectionSpec::new(0, 0))?;
        document.edit_core()?.type_text(1, "x", 0)?;
    }
    assert!(state.activate_tab(a_tab));

    assert!(state.begin_close_flow(CloseScope::Current, Some(b_tab)));
    assert!(matches!(
        state.advance_close_flow(false, |_, _| {}).action(),
        CloseFlowAction::Prompt
    ));
    let progress = state
        .resolve_close_flow(CloseChoice::Discard, false, |_, _| {})
        .ok_or("放弃后应有推进结果")?;
    assert_eq!(progress.closed().len(), 1);
    assert_eq!(progress.closed()[0].tab(), b_tab);
    assert!(!progress.closed()[0].was_active());
    assert!(matches!(progress.action(), CloseFlowAction::Finished(_)));
    assert_eq!(state.tab_count(), 1);
    assert_eq!(state.active_tab(), Some(a_tab), "关闭其它标签不改变活动项");
    assert!(
        state.session_at(b_owner).is_none(),
        "关闭后迟到回执不得命中"
    );

    // 活动组合标签必须先等组合结束；结束后同一序列完成关闭。
    {
        let document = state
            .session_mut()
            .and_then(|session| session.document_mut())
            .ok_or("缺少活动文档")?;
        document
            .edit_core()?
            .open_block(0..2, SelectionSpec::new(0, 0))?;
        document.edit_core()?.composition_start("候", 1)?;
    }
    assert!(state.begin_close_flow(CloseScope::Current, None));
    assert!(matches!(
        state.advance_close_flow(false, |_, _| {}).action(),
        CloseFlowAction::Wait
    ));
    assert_eq!(state.tab_count(), 1, "组合未结算时不得关闭");
    state
        .session_mut()
        .and_then(|session| session.document_mut())
        .ok_or("缺少活动文档")?
        .edit_core()?
        .composition_cancel(2)?;
    let progress = state.advance_close_flow(false, |_, _| {});
    assert_eq!(progress.closed().len(), 1);
    assert_eq!(progress.closed()[0].tab(), a_tab);
    assert!(progress.closed()[0].was_active());
    assert_eq!(state.tab_count(), 0, "最后一个标签关闭后仍是可再建的空窗口");
    assert!(state.open_tab().is_some(), "最后一个标签关闭后仍可新建");

    // 图片标签没有会话，直接移除。
    let image = state
        .open_image_tab(PathBuf::from("photo.png"))
        .ok_or("应可打开图片标签")?;
    assert!(state.begin_close_flow(CloseScope::Current, Some(image)));
    let progress = state.advance_close_flow(false, |_, _| {});
    assert_eq!(progress.closed().len(), 1);
    assert_eq!(progress.closed()[0].tab(), image);
    assert!(!state.has_tab(image), "图片标签关闭后不得残留");
    assert_eq!(state.tab_count(), 1, "先前新建的空标签仍在");
    Ok(())
}

/// 保存结算到关闭序列的分类映射，以及停止原因的反馈键。
#[test]
fn save_settlement_maps_to_close_outcomes_and_stop_feedback() {
    use crate::close_flow::{SaveOutcome, StopReason};
    use crate::document::SaveResult;

    assert_eq!(
        super::save_outcome_for(SaveResult::Saved),
        SaveOutcome::Saved
    );
    assert_eq!(
        super::save_outcome_for(SaveResult::SavedUncertain),
        SaveOutcome::Failed,
        "无法确认的写入不得按已保存处理"
    );
    assert_eq!(
        super::save_outcome_for(SaveResult::Conflict),
        SaveOutcome::Conflict
    );
    assert_eq!(
        super::save_outcome_for(SaveResult::Failed),
        SaveOutcome::Failed
    );
    assert_eq!(
        super::save_outcome_for(SaveResult::Cancelled),
        SaveOutcome::SelectorCancelled
    );
    assert_eq!(
        super::save_outcome_for(SaveResult::Stale),
        SaveOutcome::Failed,
        "迟到回执不得让关闭序列误以为已保存"
    );

    assert_eq!(super::save_stop_feedback(StopReason::Cancelled), None);
    assert_eq!(
        super::save_stop_feedback(StopReason::SaveFailed),
        Some("document.save_failed")
    );
    assert_eq!(
        super::save_stop_feedback(StopReason::SaveConflict),
        Some("document.save_conflict")
    );
    assert_eq!(
        super::save_stop_feedback(StopReason::PermissionDenied),
        Some("document.save_unavailable")
    );
    assert_eq!(
        super::save_stop_feedback(StopReason::SelectorCancelled),
        Some("document.save_cancelled")
    );
}

#[test]
fn quit_sequence_starts_ready_windows_in_order_and_quits_at_the_end() {
    use super::{QuitSequence, QuitStep, QuitWindowState};

    let mut sequence = QuitSequence::new(vec![
        QuitWindowState::Ready,
        QuitWindowState::Empty,
        QuitWindowState::Closed,
        QuitWindowState::Ready,
        QuitWindowState::Empty,
    ]);
    assert_eq!(sequence.advance(), QuitStep::Start(0));
    assert_eq!(sequence.advance(), QuitStep::Start(3));
    assert_eq!(sequence.advance(), QuitStep::Quit);
}

#[test]
fn quit_sequence_cancels_when_a_window_is_busy() {
    use super::{QuitSequence, QuitStep, QuitWindowState};

    let mut sequence = QuitSequence::new(vec![QuitWindowState::Ready, QuitWindowState::Busy]);
    assert_eq!(sequence.advance(), QuitStep::Start(0));
    assert_eq!(sequence.advance(), QuitStep::Cancel);

    let mut busy_first = QuitSequence::new(vec![QuitWindowState::Busy, QuitWindowState::Ready]);
    assert_eq!(busy_first.advance(), QuitStep::Cancel);
}

#[test]
fn quit_sequence_without_ready_windows_quits_immediately() {
    use super::{QuitSequence, QuitStep, QuitWindowState};

    let mut skipped = QuitSequence::new(vec![QuitWindowState::Empty, QuitWindowState::Closed]);
    assert_eq!(skipped.advance(), QuitStep::Quit);

    let mut empty = QuitSequence::new(Vec::new());
    assert_eq!(empty.advance(), QuitStep::Quit);
}

#[test]
fn quit_scope_finish_leaves_window_release_to_the_platform() -> Result<(), Box<dyn Error>> {
    use super::{CloseFlowAction, CloseFlowFinish, CloseScope};

    let mut quitting = super::NativeOpenCoordinator::for_test(super::open_limits());
    assert!(quitting.begin_close_flow(CloseScope::Quit, None));
    let progress = quitting.advance_close_flow(false, |_, _| {});
    let finished = match progress.action() {
        CloseFlowAction::Finished(finished) => finished.clone(),
        other => return Err(format!("空窗退出范围应直接完成：{other:?}").into()),
    };
    assert_eq!(finished.scope(), CloseScope::Quit);
    assert_eq!(
        quitting.finish_close_flow_scope(finished.scope()),
        CloseFlowFinish::QuitApplication
    );
    assert!(
        !quitting.closed,
        "退出范围不得提前结算窗口，平台退出通知仍要收尾"
    );

    let mut closing = super::NativeOpenCoordinator::for_test(super::open_limits());
    assert!(closing.begin_close_flow(CloseScope::Window, None));
    let progress = closing.advance_close_flow(false, |_, _| {});
    let finished = match progress.action() {
        CloseFlowAction::Finished(finished) => finished.clone(),
        other => return Err(format!("空窗整窗范围应直接完成：{other:?}").into()),
    };
    assert_eq!(finished.scope(), CloseScope::Window);
    assert_eq!(
        closing.finish_close_flow_scope(finished.scope()),
        CloseFlowFinish::CloseWindow
    );
    assert!(closing.closed, "整窗范围完成后窗口必须结算");
    Ok(())
}

#[test]
fn result_class_feedback_never_enters_the_banner_slot() {
    // 结果类提示由窗口侧写入口分流到底部浮层；协调器的横幅槽只装横幅类。
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    state.set_feedback("document.save_failed");
    assert_eq!(state.feedback_key(), Some("document.save_failed"));
    state.clear_feedback();
    assert_eq!(state.feedback_key(), None);
}

#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "结果类提示必须走窗口侧 publish_feedback")]
fn banner_slot_rejects_result_class_keys() {
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    state.set_feedback("document.save_saved");
}

#[test]
fn save_settlement_carries_the_result_key_without_touching_the_banner_slot()
-> Result<(), Box<dyn Error>> {
    // 保存结算把结果键交给窗口侧分流，横幅槽保持为空，二者不互相占用。
    let mut state = super::NativeOpenCoordinator::for_test(super::open_limits());
    let directory = WindowSaveDir::create("aline-window-save-slot")?;
    let target = directory.0.join("notes.md");
    std::fs::write(&target, b"x\n")?;
    open_window_document(&mut state, &target, b"x\n")?;
    let job = state.request_save().ok_or("首次保存应返回后台工作")?;
    let completion = job.run();
    let settlement = state.settle_save(state.owner(), completion);
    assert_eq!(settlement.feedback, Some("document.save_saved"));
    assert_eq!(state.feedback_key(), None, "结果键不得占用横幅槽");
    Ok(())
}

#[test]
fn every_result_class_key_resolves_to_a_message() -> Result<(), Box<dyn Error>> {
    // 浮层按已解析文案绘制；键若解析不出文案，浮层会渲染成空卡片。
    for locale in [aline_app_core::Locale::ZhCn, aline_app_core::Locale::En] {
        let translator = aline_app_core::Translator::embedded(locale)?;
        let copy = super::NativeWindowCopy::new(translator)?;
        for key in super::toast::RESULT_KEYS {
            let message = copy
                .errors
                .get(key)
                .cloned()
                .or_else(|| copy.sidebar.message(key))
                .ok_or_else(|| format!("结果键 {key} 没有可解析的文案"))?;
            assert!(!message.is_empty(), "结果键 {key} 的文案为空");
        }
    }
    Ok(())
}

//! 只在隔离采集器创建的临时 HOME 内提交合法阈值。原文档不允许隐式切换；
//! 发布后保留一帧原文档，再独立关闭和重开，不能用启动配置代替设置变化。
use super::super::SettingsGlobal;
use super::{
    Context, EditorMode, M6Phase, NativeDocumentWindow, PriorDocument, ProbeCase, ProbeState,
    StageTimer, Window,
};
use std::path::{Path, PathBuf};

const NEW: usize = 1024 * 1024;

pub(super) struct PendingSettings {
    generation: u64,
    timer: StageTimer,
    prior: PriorDocument,
}

fn isolated_target(home: &Path, settings: &Path) -> bool {
    let Some(name) = home.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    home.parent() == Some(Path::new("/tmp"))
        && name.starts_with("aline-v05-")
        && name.len() > 10
        && settings == home.join("Library/Application Support/Aline/settings.toml")
        && settings.canonicalize().is_ok_and(|real| {
            real == Path::new("/private").join(settings.strip_prefix("/").unwrap_or(settings))
        })
}

impl NativeDocumentWindow {
    pub(super) fn m6_start_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<PendingSettings, String> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or("missing-home")?;
        let settings = std::env::var_os("ALINE_M6_ISOLATED_SETTINGS")
            .map(PathBuf::from)
            .ok_or("missing-settings")?;
        if !isolated_target(&home, &settings)
            || !cx
                .global::<SettingsGlobal>()
                .with(|owner| owner.targets_path(&settings) && owner.issues().is_empty())
        {
            return Err("settings-not-isolated".into());
        }
        let doc = self
            .state
            .session()
            .and_then(|s| s.document())
            .ok_or("no-document")?;
        if doc.core().mode() != EditorMode::Visual
            || self.state.large_document_source_threshold != 4 * NEW
            || self.preferences.is_open()
            || self.preferences.writing()
        {
            return Err("threshold-unexpected-initial-state".into());
        }
        let prior = PriorDocument::capture(doc);
        let generation = cx
            .global::<SettingsGlobal>()
            .with(|owner| owner.generation());
        let timer = StageTimer::start();
        if !self.probe_submit_threshold(NEW as u64, window, cx) {
            return Err("threshold-submission-not-started".into());
        }
        Ok(PendingSettings {
            generation,
            timer,
            prior,
        })
    }

    pub(super) fn m6_poll_settings(
        &mut self,
        probe: &mut ProbeState,
        case: &ProbeCase,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preferences.writing() {
            self.m6_check_timeout(probe, case, window, cx);
            return;
        }
        let Some(run) = probe.m6.as_mut() else {
            return;
        };
        let Some(active) = run.active.as_mut() else {
            return;
        };
        let current = self.state.session().and_then(|s| s.document());
        if let Some(pending) = run.pending_settings.take()
            && pending.prior.matches(current)
            && current.is_some_and(|d| d.core().mode() == EditorMode::Visual)
            && self.state.large_document_source_threshold == NEW
            && cx.global::<SettingsGlobal>().with(|owner| {
                !owner.writing()
                    && owner.issues().is_empty()
                    && owner
                        .settings()
                        .effective()
                        .editor
                        .large_document_source_threshold_bytes
                        == NEW as u64
                    && pending.generation.checked_add(1) == Some(owner.generation())
            })
        {
            active
                .stages
                .push(("settings_apply", pending.timer.finish()));
            self.close_preferences(window, cx);
            if !self.preferences.is_open() {
                active.behavior =
                    "settings-published old=4194304 new=1048576 current=visual unchanged".into();
                active.awaiting_parse = true;
                run.phase = M6Phase::WaitingFrame;
                probe.m6_arm_frame();
                cx.notify();
                return;
            }
        }
        active.failure = true;
        active.behavior = "settings-publication-or-prior-document-mismatch".into();
        self.m6_finish_active(probe, case, window, cx, Some("behavior-failure"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn threshold_probe_refuses_normal_home_and_unrelated_targets() {
        for home in [
            "/Users/test",
            "/tmp/ordinary",
            "/tmp/aline-v05-unrelated/subdir",
        ] {
            let home = Path::new(home);
            assert!(!isolated_target(
                home,
                &home.join("Library/Application Support/Aline/settings.toml")
            ));
        }
        assert!(!isolated_target(
            Path::new("/tmp/aline-v05-abcdefgh"),
            Path::new("/Users/test/settings.toml")
        ));
    }
}

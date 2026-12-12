//! 锁定 GPUI 场景诊断帧身份的窗口外回归。

use gpui::Scene;

#[test]
fn diagnostic_frame_label_has_stable_format() {
    assert_eq!(gpui::diagnostic_frame_label(42), "aline-frame-42");
}

#[test]
fn diagnostic_frame_id_is_nonzero_single_use_and_cleared_with_scene() {
    let mut scene = Scene::default();
    assert_eq!(scene.diagnostic_frame_id(), None);

    scene.set_diagnostic_frame_id(0);
    assert_eq!(scene.diagnostic_frame_id(), None, "零值不得成为帧身份");

    scene.set_diagnostic_frame_id(42);
    assert_eq!(scene.diagnostic_frame_id(), Some(42));
    assert_eq!(
        scene.take_diagnostic_frame_id(),
        Some(42),
        "第一次取走应返回值"
    );
    assert_eq!(scene.diagnostic_frame_id(), None);
    assert_eq!(
        scene.take_diagnostic_frame_id(),
        None,
        "重复读取不得返回旧身份"
    );

    scene.set_diagnostic_frame_id(7);
    scene.clear();
    assert_eq!(
        scene.diagnostic_frame_id(),
        None,
        "Scene::clear 必须清除帧身份"
    );
}

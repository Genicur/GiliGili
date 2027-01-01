use crate::common::*;
use nsh_core::Checked;

#[test]
fn visitor_check_is_opt_in_and_independent_of_recording_sent_comments() -> Result<(), String> {
    let (_root, mut ui) = guest_with_device(false, false, false, true, Some(800))?;
    ui.wait_for("id:rail-settings")?;
    ui.press("id:rail-settings")?;
    ui.wait_for("id:settings-search")?;
    ui.press("id:settings-search")?;
    ui.type_text("id:settings-query", "防吞")?;
    ui.press("id:settings-results >> text:发布后检查游客可见性")?;
    let check = "id:settings-check-visibility";
    ui.wait_for(check)?;
    assert_eq!(
        ui.screen().accessibility_state(check)?.checked,
        Some(Checked::False)
    );
    ui.press(check)?;
    wait_checked(&mut ui, check, Checked::True)?;
    let saved = mobile_client::load_preferences().map_err(|_| "preferences")?;
    assert!(saved.interactions.check_visibility && saved.comments.record_sent);
    let data = mobile_client::backup::export(&saved).map_err(|_| "export")?;
    assert!(!data.contains("check_visibility"));
    let record = "id:settings-record-sent";
    ui.press(record)?;
    wait_checked(&mut ui, record, Checked::False)?;
    let saved = mobile_client::load_preferences().map_err(|_| "preferences")?;
    assert!(saved.interactions.check_visibility && !saved.comments.record_sent);
    Ok(())
}

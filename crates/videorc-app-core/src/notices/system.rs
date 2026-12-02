//! Navigation for system notification clicks.

use super::NoticeAction;
use crate::livestream::watchdog_notify;
use crate::nav::PageId;
use crate::settings_page::SettingsTab;

/// A newer update replaces the previous update-ready notification.
pub const UPDATE_READY_TAG: &str = "videorc-update-ready";

pub fn click_action(tag: &str) -> Option<NoticeAction> {
    if tag == UPDATE_READY_TAG {
        return Some(NoticeAction::OpenSettings(SettingsTab::About));
    }
    watchdog_notify::alert_of_tag(tag)
        .filter(|id| !id.is_empty())
        .map(|_| NoticeAction::OpenPage(PageId::Studio))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_click_opens_studio() {
        assert_eq!(
            click_action(&watchdog_notify::tag("test-alert")),
            Some(NoticeAction::OpenPage(PageId::Studio))
        );
    }

    #[test]
    fn update_ready_click_opens_about() {
        assert_eq!(
            click_action(UPDATE_READY_TAG),
            Some(NoticeAction::OpenSettings(SettingsTab::About))
        );
    }

    #[test]
    fn unrelated_or_incomplete_tags_do_not_navigate() {
        assert_eq!(click_action("other-notice"), None);
        assert_eq!(click_action(&watchdog_notify::tag("")), None);
        assert_eq!(click_action("videorc-update-ready-other"), None);
    }
}

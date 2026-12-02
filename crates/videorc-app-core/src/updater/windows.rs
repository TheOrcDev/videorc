//! Startup feed policy specific to the GPUI app on Windows.

use super::UnsupportedReason;
use super::rules::launch::{LaunchFacts, LaunchPlan, UpdaterHost, launch_plan};
use super::rules::windows_pilot::WindowsUpdaterStartupConfig;

/// The choices that can affect GPUI's public feed. Electron pilot credentials
/// are discarded after startup parsing.
#[derive(Clone, Copy, Default)]
pub struct FeedConfig {
    background_disabled: bool,
    operator_pilot_requested: bool,
}

impl From<WindowsUpdaterStartupConfig> for FeedConfig {
    fn from(config: WindowsUpdaterStartupConfig) -> Self {
        Self {
            background_disabled: config.background_updates_disabled,
            operator_pilot_requested: config.pilot.is_some(),
        }
    }
}

impl FeedConfig {
    pub fn launch_plan(self, packaged: bool) -> LaunchPlan {
        // Electron's pilot feed serves a different app under the same file
        // name and publisher. An explicit pin must not fall through to GPUI's
        // public feed, and signing into Videorc never changes that public feed.
        if packaged && self.operator_pilot_requested {
            return LaunchPlan::Unsupported {
                reason: Some(UnsupportedReason::WindowsFeedUnpublished),
            };
        }

        launch_plan(&LaunchFacts {
            host: UpdaterHost::Windows,
            packaged,
            background_disabled: self.background_disabled,
            pilot_config_refused: false,
            linux_notice_source: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::updater::rules::windows_pilot::{
        DISABLE_AUTO_UPDATE_ENV, PilotConfigError, WINDOWS_PILOT_UPDATE_ENV,
        WINDOWS_PILOT_UPDATE_TOKEN_ENV, consume_windows_updater_startup_config,
    };
    use crate::updater::{
        NoFeed, UpdateRowControl, UpdateRowView, UpdateStatus, Updater, update_row_view,
    };

    #[test]
    fn public_feed_can_check_automatically_or_on_request() {
        assert_eq!(FeedConfig::default().launch_plan(false), LaunchPlan::Off);
        assert_eq!(
            FeedConfig::default().launch_plan(true),
            LaunchPlan::Background
        );

        let mut env = HashMap::from([(DISABLE_AUTO_UPDATE_ENV.to_string(), "1".to_string())]);
        let config =
            FeedConfig::from(consume_windows_updater_startup_config(&mut env, true).unwrap());
        assert_eq!(config.launch_plan(true), LaunchPlan::OnRequest);
    }

    #[test]
    fn operator_pin_blocks_checks_and_keeps_the_account_page_state() {
        for background_opt_out in ["0", "1"] {
            let mut env = HashMap::from([
                (WINDOWS_PILOT_UPDATE_ENV.to_string(), "1".to_string()),
                (WINDOWS_PILOT_UPDATE_TOKEN_ENV.to_string(), "x".repeat(32)),
                (
                    DISABLE_AUTO_UPDATE_ENV.to_string(),
                    background_opt_out.to_string(),
                ),
            ]);
            let config =
                FeedConfig::from(consume_windows_updater_startup_config(&mut env, true).unwrap());
            assert!(!env.contains_key(WINDOWS_PILOT_UPDATE_TOKEN_ENV));
            assert_eq!(config.launch_plan(false), LaunchPlan::Off);
            let LaunchPlan::Unsupported { reason } = config.launch_plan(true) else {
                panic!("an Electron pilot pin must block the updater");
            };
            let updater = Updater::new(NoFeed { reason }, UpdateStatus::Unsupported { reason });
            updater.check();
            assert!(!updater.install(false));
            assert_eq!(
                update_row_view(&updater.status(), false),
                UpdateRowView::Row {
                    description: "No Windows update is published for you yet. Sign in to get Windows Alpha updates on their own, or download the newest build from your account page.".into(),
                    control: Some(UpdateRowControl::Link {
                        label: "Open account page",
                        page: "account",
                    }),
                },
            );
        }
    }

    #[test]
    fn malformed_operator_pin_is_refused_and_the_token_is_removed() {
        let mut env = HashMap::from([
            (WINDOWS_PILOT_UPDATE_ENV.to_string(), "1".to_string()),
            (
                WINDOWS_PILOT_UPDATE_TOKEN_ENV.to_string(),
                "short".to_string(),
            ),
        ]);
        assert_eq!(
            consume_windows_updater_startup_config(&mut env, true),
            Err(PilotConfigError::Token),
        );
        assert!(!env.contains_key(WINDOWS_PILOT_UPDATE_TOKEN_ENV));
    }
}

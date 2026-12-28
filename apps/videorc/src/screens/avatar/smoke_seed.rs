//! Debug-only parity seed wiring (`studio-avatar-parity-seed`) for Avatar
//! onboarding (`P1077`-`P1093`) and Alive creator (`P1133`-`P1149`). Never
//! triggers real cloud AI calls and is compiled out of release builds.

use gpui::Context;
use videorc_app_core::studio::SmokeAvatarParitySeed;

use super::AvatarScreen;

impl AvatarScreen {
    pub(super) fn apply_smoke_avatar_seed(
        &mut self,
        seed: Option<SmokeAvatarParitySeed>,
        cx: &mut Context<Self>,
    ) {
        self.smoke_avatar_seed = seed.clone();
        if let Some(seed) = seed {
            self.loading = false;
            if let Some(signed_in) = seed.signed_in {
                self.signed_in = signed_in;
            }
            if let Some(entitled) = seed.entitled {
                self.entitled = entitled;
            }
            if let Some(consented) = seed.consented {
                self.consented = consented;
            }
            if let Some(capabilities) = seed.capabilities {
                self.capabilities = Some(capabilities);
            }
            if let Some(onboarding) = seed.onboarding.as_ref() {
                self.seed_onboarding_for_smoke(onboarding, cx);
            } else {
                self.clear_onboarding_for_smoke(cx);
            }
            if let Some(creator) = seed.creator.as_ref() {
                self.seed_creator_for_smoke(creator, cx);
            } else {
                self.clear_creator_for_smoke(cx);
            }
            cx.notify();
        } else {
            self.clear_onboarding_for_smoke(cx);
            self.clear_creator_for_smoke(cx);
            // While the page follows the account store, `refresh` reads no
            // `account.get`, and the store's changes were held off while the
            // seed was set: take "signed in" from the store again, as
            // `follow_account` does, or the seeded value stays until the
            // next account change.
            if self.follows_account
                && let Some(shared) = cx.try_global::<crate::app::accounts::Shared>()
            {
                self.signed_in = shared.accounts.now().account.is_signed_in();
            }
            self.refresh(cx);
            cx.notify();
        }
    }
}

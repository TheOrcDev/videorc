//! Which camera stands beside the main one (plan 279 M5, W169), drawn the same
//! on the Scene page and in Studio. A camera that isn't ready is turned on by
//! the pick; until it sends pictures it has the pending mark.

use gpui::{App, SharedString};
use videorc_app_core::cameras::copy;
use videorc_app_core::studio::cameras::SecondCameraView;
use videorc_kit::segmented_control::{Segment, SegmentedControl};

use crate::screens::scene::layout::pending_body;

pub fn control(
    id: &'static str,
    view: &SecondCameraView,
    pick: impl Fn(String, &mut App) + 'static,
) -> SegmentedControl {
    let mut control = SegmentedControl::new(id)
        .accessibility_label(copy::SECOND_CAMERA)
        .manual(true)
        .fit(true)
        .value(view.shown.clone())
        .on_change(move |value, _, cx| pick(value.to_string(), cx));
    for camera in &view.cameras {
        let name = SharedString::from(camera.name.clone());
        let mut segment =
            Segment::new(camera.id.clone(), name.clone()).disabled(camera.locked.is_some());
        if let Some(reason) = camera.locked {
            segment = segment.tooltip(reason);
        }
        if view.opening.as_ref() == Some(&camera.id) {
            segment = segment.child(pending_body(&camera.id, name));
        }
        control = control.option(segment);
    }
    control
}
